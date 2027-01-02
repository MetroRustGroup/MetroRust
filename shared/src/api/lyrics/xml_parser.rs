use crate::api::lyrics::lyrics_error::LyricsError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlChild>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlChild {
    Element(XmlNode),
    Text(String),
}

impl XmlNode {
    pub fn local_name(&self) -> &str {
        self.name
            .rsplit_once(':')
            .map(|(_, local)| local)
            .unwrap_or(&self.name)
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn attr_local(&self, local_key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| {
                let local = k.rsplit_once(':').map(|(_, l)| l).unwrap_or(k.as_str());
                local == local_key
            })
            .map(|(_, v)| v.as_str())
    }

    pub fn text_content(&self) -> String {
        let mut out = String::new();
        for child in &self.children {
            match child {
                XmlChild::Text(t) => out.push_str(t),
                XmlChild::Element(el) => out.push_str(&el.text_content()),
            }
        }
        out
    }
}

pub fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

pub fn parse_xml(raw: &str) -> Result<XmlNode, LyricsError> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();

    while pos < len {
        if bytes[pos] == b'<' {
            if raw[pos..].starts_with("<!--") {
                let end = raw[pos + 4..]
                    .find("-->")
                    .ok_or_else(|| LyricsError::Xml("Unclosed XML comment".to_string()))?;
                pos += 4 + end + 3;
                continue;
            }
            if raw[pos..].starts_with("<![CDATA[") {
                let end = raw[pos + 9..]
                    .find("]]>")
                    .ok_or_else(|| LyricsError::Xml("Unclosed CDATA section".to_string()))?;
                let cdata = raw[pos + 9..pos + 9 + end].to_string();
                if let Some(top) = stack.last_mut() {
                    top.children.push(XmlChild::Text(cdata));
                }
                pos += 9 + end + 3;
                continue;
            }
            if raw[pos..].starts_with("<?") {
                let end = raw[pos + 2..]
                    .find("?>")
                    .ok_or_else(|| LyricsError::Xml("Unclosed processing instruction".to_string()))?;
                pos += 2 + end + 2;
                continue;
            }
            if raw[pos..].starts_with("<!") {
                let end = raw[pos + 2..]
                    .find('>')
                    .ok_or_else(|| LyricsError::Xml("Unclosed declaration".to_string()))?;
                pos += 2 + end + 1;
                continue;
            }

            let gt = find_tag_end(raw, pos + 1)?;
            let tag_inner = raw[pos + 1..gt].trim();
            pos = gt + 1;

            if let Some(closing) = tag_inner.strip_prefix('/') {
                let close_name = closing.trim();
                let popped = stack
                    .pop()
                    .ok_or_else(|| LyricsError::Xml(format!("Unexpected closing tag </{close_name}>")))?;
                if popped.name != close_name {
                    return Err(LyricsError::Xml(format!(
                        "Mismatched closing tag </{close_name}> for <{}>",
                        popped.name
                    )));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlChild::Element(popped));
                } else {
                    roots.push(popped);
                }
                continue;
            }

            let self_closing = tag_inner.ends_with('/');
            let content = if self_closing {
                tag_inner[..tag_inner.len() - 1].trim_end()
            } else {
                tag_inner
            };

            let (name, attrs) = parse_tag_header(content)?;
            let node = XmlNode {
                name,
                attrs,
                children: Vec::new(),
            };
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlChild::Element(node));
                } else {
                    roots.push(node);
                }
            } else {
                stack.push(node);
            }
        } else {
            let next_lt = raw[pos..].find('<').map(|i| pos + i).unwrap_or(len);
            let txt = decode_xml_entities(&raw[pos..next_lt]);
            if !txt.is_empty() {
                if let Some(top) = stack.last_mut() {
                    top.children.push(XmlChild::Text(txt));
                }
            }
            pos = next_lt;
        }
    }

    if !stack.is_empty() {
        return Err(LyricsError::Xml("Unclosed XML elements".to_string()));
    }
    roots
        .into_iter()
        .next()
        .ok_or_else(|| LyricsError::Xml("Empty XML document".to_string()))
}

fn find_tag_end(raw: &str, start: usize) -> Result<usize, LyricsError> {
    let bytes = raw.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Ok(i);
        }
        i += 1;
    }
    Err(LyricsError::Xml("Unclosed XML tag".to_string()))
}

fn parse_tag_header(content: &str) -> Result<(String, Vec<(String, String)>), LyricsError> {
    let mut chars = content.char_indices().peekable();
    while let Some(&(_, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else {
            break;
        }
    }
    let name_start = chars.peek().map(|&(i, _)| i).unwrap_or(0);
    while let Some(&(_, c)) = chars.peek() {
        if c.is_whitespace() {
            break;
        }
        chars.next();
    }
    let name_end = chars.peek().map(|&(i, _)| i).unwrap_or(content.len());
    let name = content[name_start..name_end].to_string();
    if name.is_empty() {
        return Err(LyricsError::Xml("Empty XML tag name".to_string()));
    }

    let mut attrs = Vec::new();
    let mut rest = &content[name_end..];
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let Some(eq) = rest.find('=') else {
            break;
        };
        let key = rest[..eq].trim().to_string();
        rest = rest[eq + 1..].trim_start();
        let Some(q) = rest.chars().next().filter(|&c| c == '"' || c == '\'') else {
            break;
        };
        rest = &rest[1..];
        let Some(end_q) = rest.find(q) else {
            return Err(LyricsError::Xml("Unterminated XML attribute value".to_string()));
        };
        let val = decode_xml_entities(&rest[..end_q]);
        attrs.push((key, val));
        rest = &rest[end_q + 1..];
    }

    Ok((name, attrs))
}
