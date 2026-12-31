use crate::auth::account_selection::{sanitize_auth_user, sanitize_data_sync_id};
use crate::auth::youtube_session::{has_supported_youtube_auth_cookie, sanitize_cookie_string};
use crate::storage::app_cache_dir;
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Deserialize)]
pub struct WebLoginPayload {
    pub cookie: String,
    #[serde(default)]
    pub visitor_data: String,
    #[serde(default)]
    pub data_sync_id: String,
    #[serde(default)]
    pub auth_user: String,
}

pub fn webview_data_dir() -> PathBuf {
    app_cache_dir().join("webview")
}

pub fn clear_webview_data() {
    let _ = fs::remove_dir_all(webview_data_dir());
}

#[cfg(target_os = "linux")]
const LOGIN_SCRIPT: &str = r#"
import json, os, sys
os.environ.setdefault("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1")
import gi
for ver in ("4.1", "4.0"):
    try:
        gi.require_version("Gtk", "3.0")
        gi.require_version("WebKit2", ver)
        break
    except ValueError:
        continue
from gi.repository import Gtk, WebKit2, GLib

DATA_DIR = sys.argv[1]
LOGIN_URL = "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com"
UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36"
AUTH_KEYS = ("SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID")

mgr = WebKit2.WebsiteDataManager(
    base_data_directory=DATA_DIR,
    base_cache_directory=DATA_DIR,
)
ctx = WebKit2.WebContext.new_with_website_data_manager(mgr)
cookie_mgr = mgr.get_cookie_manager()

settings = WebKit2.Settings()
settings.set_user_agent(UA)
settings.set_enable_javascript(True)

view = WebKit2.WebView.new_with_context(ctx)
view.set_settings(settings)

win = Gtk.Window(title="Sign in to YouTube Music")
win.set_default_size(600, 720)
win.set_position(Gtk.WindowPosition.CENTER)
win.add(view)

state = {"done": False, "busy": False}

def finish_with_payload(payload):
    if state["done"]:
        return
    state["done"] = True
    print("METRORUST_AUTH:" + json.dumps(payload), flush=True)
    Gtk.main_quit()

def try_collect():
    if state["done"] or state["busy"]:
        return
    uri = view.get_uri() or ""
    if not uri.startswith("https://music.youtube.com"):
        return
    state["busy"] = True
    js = """(function(){
        try {
            return JSON.stringify({
                cookie: document.cookie || '',
                visitor_data: (globalThis.ytcfg && globalThis.ytcfg.get && globalThis.ytcfg.get('VISITOR_DATA')) || '',
                data_sync_id: (globalThis.ytcfg && globalThis.ytcfg.get && globalThis.ytcfg.get('DATASYNC_ID')) || '',
                auth_user: String((globalThis.ytcfg && globalThis.ytcfg.get && globalThis.ytcfg.get('SESSION_INDEX')) ?? '0')
            });
        } catch(e) { return ''; }
    })()"""

    def on_js_done(obj, res):
        cfg = None
        try:
            if hasattr(view, "evaluate_javascript_finish"):
                val = view.evaluate_javascript_finish(res)
                raw = val.to_string() if val else ""
            else:
                r = view.run_javascript_finish(res)
                raw = r.get_js_value().to_string() if r else ""
            if raw:
                cfg = json.loads(raw)
        except Exception:
            cfg = None

        if not cfg or not cfg.get("visitor_data"):
            state["busy"] = False
            return

        collected = {}
        urls = [
            "https://music.youtube.com",
            "https://www.youtube.com",
            "https://accounts.google.com",
            "https://google.com",
        ]
        pending = [len(urls)]

        def parse_js_cookies():
            for pair in cfg.get("cookie", "").split(";"):
                if "=" in pair:
                    k, v = pair.strip().split("=", 1)
                    if k and v and k not in collected:
                        collected[k] = v

        def on_cookies(cm, cres):
            try:
                for c in cm.get_cookies_finish(cres):
                    name = c.get_name()
                    val = c.get_value()
                    if name and val and name not in collected:
                        collected[name] = val
            except Exception:
                pass
            pending[0] -= 1
            if pending[0] == 0:
                parse_js_cookies()
                if any(collected.get(k) for k in AUTH_KEYS):
                    cookie_str = "; ".join(f"{k}={v}" for k, v in collected.items())
                    finish_with_payload({
                        "cookie": cookie_str,
                        "visitor_data": cfg.get("visitor_data", ""),
                        "data_sync_id": cfg.get("data_sync_id", ""),
                        "auth_user": cfg.get("auth_user", "0"),
                    })
                else:
                    state["busy"] = False

        for u in urls:
            cookie_mgr.get_cookies(u, None, on_cookies)

    if hasattr(view, "evaluate_javascript"):
        view.evaluate_javascript(js, -1, None, None, None, on_js_done)
    else:
        view.run_javascript(js, None, on_js_done)

def on_load_changed(_v, event):
    if event == WebKit2.LoadEvent.FINISHED:
        try_collect()

view.connect("load-changed", on_load_changed)
GLib.timeout_add(900, lambda: (try_collect(), not state["done"])[1])
win.connect("delete-event", lambda *_: (Gtk.main_quit(), False)[1])

win.show_all()
view.load_uri(LOGIN_URL)
Gtk.main()
"#;

/// Launches an isolated GTK/WebKit2 sign-in window matching Metrolist's `LoginDialog.kt`.
#[cfg(target_os = "linux")]
pub fn launch_webview_login() -> Result<WebLoginPayload, String> {
    let dir = webview_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to prepare WebView storage: {e}"))?;

    let output = Command::new("python3")
        .arg("-c")
        .arg(LOGIN_SCRIPT)
        .arg(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not launch sign-in browser (python3): {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(json_str) = line.strip_prefix("METRORUST_AUTH:") {
            let mut payload: WebLoginPayload = serde_json::from_str(json_str)
                .map_err(|e| format!("Invalid WebView auth payload: {e}"))?;
            payload.cookie = sanitize_cookie_string(&payload.cookie);
            payload.data_sync_id = sanitize_data_sync_id(&payload.data_sync_id);
            payload.auth_user = sanitize_auth_user(&payload.auth_user);
            if !has_supported_youtube_auth_cookie(&payload.cookie) {
                return Err("WebView did not capture SAPISID auth cookies".to_string());
            }
            return Ok(payload);
        }
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("WebKit2") || stderr.contains("gi") {
        Err("System WebKit2 runtime missing — paste cookie manually instead".to_string())
    } else if !output.status.success() {
        let msg = stderr.trim();
        Err(if msg.is_empty() {
            "Sign-in window closed or failed".to_string()
        } else {
            format!("Sign-in failed: {msg}")
        })
    } else {
        Err("Sign-in window closed before completion".to_string())
    }
}

#[cfg(not(target_os = "linux"))]
pub fn launch_webview_login() -> Result<WebLoginPayload, String> {
    let _ = (sanitize_auth_user, sanitize_data_sync_id, has_supported_youtube_auth_cookie, sanitize_cookie_string);
    Err("In-app Google WebView sign-in is only supported on Linux; paste your cookie manually".to_string())
}
