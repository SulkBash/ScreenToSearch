use crate::models::BarcodeKind;
use crate::settings::percent_encode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub hex: String,
    pub rgb_text: String,
}

impl DetectedColor {
    pub fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r,
            g,
            b,
            hex: format!("#{r:02X}{g:02X}{b:02X}"),
            rgb_text: format!("rgb({r}, {g}, {b})"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectedEntities {
    pub url: Option<String>,
    pub email: Option<String>,
    pub color: Option<DetectedColor>,
}

/// Detects actionable entities (URL, email, CSS/hex color) in OCR text.
pub fn detect_entities(text: &str) -> DetectedEntities {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return DetectedEntities::default();
    }
    let email = extract_email(trimmed);
    let url = extract_url(trimmed);
    let color = extract_color(trimmed);
    DetectedEntities { url, email, color }
}

fn trim_token_edges(tok: &str) -> &str {
    tok.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | '!' | '?'
        )
    })
    .trim_end_matches('.')
}

fn extract_email(text: &str) -> Option<String> {
    for raw in text.split_whitespace() {
        let cleaned = trim_token_edges(raw);
        let candidate = cleaned
            .strip_prefix("mailto:")
            .or_else(|| cleaned.strip_prefix("MAILTO:"))
            .unwrap_or(cleaned);
        let candidate = candidate.split('?').next().unwrap_or(candidate);
        let Some((local, domain)) = candidate.split_once('@') else {
            continue;
        };
        if local.is_empty() || domain.is_empty() || domain.contains('@') {
            continue;
        }
        if !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-'))
        {
            continue;
        }
        if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
            continue;
        }
        if !is_valid_domain(domain, false) {
            continue;
        }
        return Some(format!("{local}@{domain}"));
    }
    None
}

fn extract_url(text: &str) -> Option<String> {
    for raw in text.split_whitespace() {
        let tok = trim_token_edges(raw);
        if tok.is_empty() || tok.contains('@') {
            continue;
        }
        if let Some(rest) = tok
            .strip_prefix("https://")
            .or_else(|| tok.strip_prefix("http://"))
            .or_else(|| tok.strip_prefix("HTTPS://"))
            .or_else(|| tok.strip_prefix("HTTP://"))
        {
            let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
            if !host.is_empty() && (host.eq_ignore_ascii_case("localhost") || is_valid_domain(host, false)) {
                let normalized = if tok.starts_with("HTTP://") {
                    format!("http://{}", &tok[7..])
                } else if tok.starts_with("HTTPS://") {
                    format!("https://{}", &tok[8..])
                } else {
                    tok.to_string()
                };
                return Some(normalized);
            }
        } else if tok.len() >= 4 {
            let host = tok.split(['/', '?', '#']).next().unwrap_or("");
            if is_valid_domain(host, true) {
                return Some(format!("https://{tok}"));
            }
        }
    }
    None
}

fn is_valid_domain(host: &str, require_known_tld: bool) -> bool {
    let host = host.trim_end_matches('.');
    if host.len() < 3 || host.len() > 253 || !host.contains('.') {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return false;
        }
    }
    let tld = labels.last().copied().unwrap_or("");
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    if !require_known_tld {
        return true;
    }
    if labels[0].eq_ignore_ascii_case("www") {
        return true;
    }
    let lower = tld.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "com" | "org" | "net" | "edu" | "gov" | "io" | "dev" | "app" | "ai" | "co" | "me" | "tv"
            | "uk" | "de" | "fr" | "jp" | "ca" | "au" | "us" | "eu" | "nl" | "es" | "it" | "br"
            | "in" | "kr" | "cn" | "gg" | "xyz" | "info" | "biz" | "tech" | "cloud" | "page"
            | "site" | "wiki" | "news" | "ly" | "to" | "sh" | "rs" | "so" | "fm" | "ch" | "se"
    )
}

fn extract_color(text: &str) -> Option<DetectedColor> {
    // 1. Hex colors: #RRGGBB, #RRGGBBAA, or #RGB
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b != b'#' {
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let rest = &text[i + 1..];
        let hex_len = rest.bytes().take_while(|c| c.is_ascii_hexdigit()).count();
        let after_ok = rest
            .as_bytes()
            .get(hex_len)
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if !after_ok {
            continue;
        }
        let digits = &rest[..hex_len];
        if hex_len == 6 || hex_len == 8 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&digits[0..2], 16),
                u8::from_str_radix(&digits[2..4], 16),
                u8::from_str_radix(&digits[4..6], 16),
            ) {
                return Some(DetectedColor::from_rgb(r, g, b));
            }
        } else if hex_len == 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&digits[0..1], 16),
                u8::from_str_radix(&digits[1..2], 16),
                u8::from_str_radix(&digits[2..3], 16),
            ) {
                return Some(DetectedColor::from_rgb(r * 17, g * 17, b * 17));
            }
        }
    }

    // 2. rgb(r, g, b) / rgba(r, g, b, a)
    let lower = text.to_ascii_lowercase();
    for prefix in ["rgba(", "rgb("] {
        if let Some(pos) = lower.find(prefix) {
            let after = &lower[pos + prefix.len()..];
            if let Some(end) = after.find(')') {
                let inside = &after[..end];
                let nums: Vec<&str> = inside
                    .split([',', ' ', '/'])
                    .filter(|s| !s.is_empty())
                    .collect();
                if nums.len() >= 3 {
                    if let (Ok(r), Ok(g), Ok(b)) = (
                        nums[0].parse::<u8>(),
                        nums[1].parse::<u8>(),
                        nums[2].parse::<u8>(),
                    ) {
                        return Some(DetectedColor::from_rgb(r, g, b));
                    }
                }
            }
        }
    }

    // 3. hsl(h, s%, l%) / hsla(...)
    for prefix in ["hsla(", "hsl("] {
        if let Some(pos) = lower.find(prefix) {
            let after = &lower[pos + prefix.len()..];
            if let Some(end) = after.find(')') {
                let inside = &after[..end];
                let parts: Vec<&str> = inside
                    .split([',', ' ', '/'])
                    .filter(|s| !s.is_empty())
                    .collect();
                if parts.len() >= 3 {
                    let h = parts[0].trim_end_matches("deg").parse::<f64>().ok();
                    let s = parts[1].strip_suffix('%').and_then(|v| v.parse::<f64>().ok());
                    let l = parts[2].strip_suffix('%').and_then(|v| v.parse::<f64>().ok());
                    if let (Some(h), Some(s), Some(l)) = (h, s, l) {
                        if (0.0..=100.0).contains(&s) && (0.0..=100.0).contains(&l) {
                            let (r, g, b) = hsl_to_rgb(h, s / 100.0, l / 100.0);
                            return Some(DetectedColor::from_rgb(r, g, b));
                        }
                    }
                }
            }
        }
    }

    None
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let h = ((h_deg % 360.0) + 360.0) % 360.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h as i32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedCodePayload {
    WebUrl {
        url: String,
    },
    Wifi {
        ssid: String,
        password: String,
        auth: String,
        hidden: bool,
    },
    VCard {
        name: String,
        email: Option<String>,
        phone: Option<String>,
        org: Option<String>,
    },
    Email {
        address: String,
        mailto: String,
        subject: Option<String>,
    },
    Phone {
        number: String,
    },
    Geo {
        lat: String,
        lon: String,
        maps_url: String,
    },
    OtpAuth {
        issuer: String,
        account: String,
    },
    PlainText {
        text: String,
    },
}

impl ParsedCodePayload {
    pub fn header_badge(&self, format: BarcodeKind) -> String {
        let kind = match self {
            Self::Wifi { .. } => "Wi-Fi",
            Self::VCard { .. } => "Contact",
            Self::Email { .. } => "Email",
            Self::Phone { .. } => "Phone",
            Self::Geo { .. } => "Location",
            Self::OtpAuth { .. } => "2FA / OTP",
            Self::WebUrl { .. } => "Link",
            Self::PlainText { .. } => return format.display_name().to_string(),
        };
        format!("{} · {kind}", format.display_name())
    }

    pub fn preview_text(&self) -> String {
        match self {
            Self::WebUrl { url } => url.clone(),
            Self::Wifi {
                ssid,
                password,
                auth,
                ..
            } => {
                let mut parts = vec![format!("Network: {ssid}")];
                if !auth.is_empty() && !auth.eq_ignore_ascii_case("nopass") {
                    parts.push(format!("Security: {auth}"));
                }
                if !password.is_empty() {
                    parts.push(format!("Password: {password}"));
                }
                parts.join("  •  ")
            }
            Self::VCard {
                name,
                email,
                phone,
                org,
            } => {
                let mut parts = Vec::new();
                if !name.is_empty() {
                    parts.push(name.clone());
                }
                if let Some(o) = org {
                    parts.push(o.clone());
                }
                if let Some(e) = email {
                    parts.push(e.clone());
                }
                if let Some(p) = phone {
                    parts.push(p.clone());
                }
                parts.join("  •  ")
            }
            Self::Email {
                address, subject, ..
            } => match subject {
                Some(s) if !s.is_empty() => format!("{address} — {s}"),
                _ => address.clone(),
            },
            Self::Phone { number } => format!("Phone: {number}"),
            Self::Geo { lat, lon, .. } => format!("Coordinates: {lat}, {lon}"),
            Self::OtpAuth { issuer, account } => {
                if issuer.is_empty() {
                    format!("Account: {account}")
                } else if account.is_empty() {
                    format!("Issuer: {issuer}")
                } else {
                    format!("{issuer} ({account})")
                }
            }
            Self::PlainText { text } => text.clone(),
        }
    }

    pub fn open_url(&self) -> Option<String> {
        match self {
            Self::WebUrl { url } => Some(url.clone()),
            Self::Email { mailto, .. } => Some(mailto.clone()),
            Self::Geo { maps_url, .. } => Some(maps_url.clone()),
            Self::VCard { email: Some(e), .. } => Some(format!("mailto:{e}")),
            _ => None,
        }
    }
}

pub fn parse_code_payload(raw: &str, _format: BarcodeKind) -> ParsedCodePayload {
    let trimmed = raw.trim();

    // 1. Web URL
    if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        if !host.is_empty() && !trimmed.chars().any(char::is_whitespace) {
            return ParsedCodePayload::WebUrl {
                url: trimmed.to_string(),
            };
        }
    }

    // 2. Wi-Fi QR: WIFI:T:WPA;S:MyNetwork;P:Secret;H:false;;
    if let Some(rest) = trimmed
        .strip_prefix("WIFI:")
        .or_else(|| trimmed.strip_prefix("wifi:"))
    {
        let fields = split_wifi_fields(rest);
        let mut ssid = String::new();
        let mut password = String::new();
        let mut auth = String::new();
        let mut hidden = false;
        for f in fields {
            if let Some((k, v)) = f.split_once(':') {
                let val = unescape_wifi(v);
                match k.to_ascii_uppercase().as_str() {
                    "S" => ssid = val,
                    "P" => password = val,
                    "T" => auth = val,
                    "H" => hidden = val.eq_ignore_ascii_case("true"),
                    _ => {}
                }
            }
        }
        if !ssid.is_empty() {
            return ParsedCodePayload::Wifi {
                ssid,
                password,
                auth,
                hidden,
            };
        }
    }

    // 3. vCard: BEGIN:VCARD ... END:VCARD
    if trimmed.to_ascii_uppercase().starts_with("BEGIN:VCARD") {
        let mut name = String::new();
        let mut email = None;
        let mut phone = None;
        let mut org = None;
        for line in trimmed.lines() {
            let line = line.trim();
            let Some((key_raw, val)) = line.split_once(':') else {
                continue;
            };
            let key = key_raw.split(';').next().unwrap_or("").to_ascii_uppercase();
            let val = val.trim();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "FN" => name = val.to_string(),
                "N" if name.is_empty() => {
                    let parts: Vec<&str> = val.split(';').filter(|s| !s.is_empty()).collect();
                    name = parts.into_iter().rev().collect::<Vec<_>>().join(" ");
                }
                "EMAIL" if email.is_none() => email = Some(val.to_string()),
                "TEL" if phone.is_none() => phone = Some(val.to_string()),
                "ORG" if org.is_none() => org = Some(val.replace(';', " ")),
                _ => {}
            }
        }
        if !name.is_empty() || email.is_some() || phone.is_some() {
            return ParsedCodePayload::VCard {
                name,
                email,
                phone,
                org,
            };
        }
    }

    // 4. mailto:
    if let Some(rest) = trimmed
        .strip_prefix("mailto:")
        .or_else(|| trimmed.strip_prefix("MAILTO:"))
    {
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        let addr = addr.trim();
        if !addr.is_empty() && addr.contains('@') {
            let mut subject = None;
            for kv in query.split('&') {
                if let Some((k, v)) = kv.split_once('=') {
                    if k.eq_ignore_ascii_case("subject") {
                        subject = Some(v.replace("%20", " ").replace('+', " "));
                    }
                }
            }
            return ParsedCodePayload::Email {
                address: addr.to_string(),
                mailto: trimmed.to_string(),
                subject,
            };
        }
    }

    // 5. tel:
    if let Some(rest) = trimmed
        .strip_prefix("tel:")
        .or_else(|| trimmed.strip_prefix("TEL:"))
    {
        let num = rest.trim();
        if !num.is_empty() {
            return ParsedCodePayload::Phone {
                number: num.to_string(),
            };
        }
    }

    // 6. geo:lat,lon
    if let Some(rest) = trimmed
        .strip_prefix("geo:")
        .or_else(|| trimmed.strip_prefix("GEO:"))
    {
        let coords = rest.split(['?', ';']).next().unwrap_or(rest);
        let parts: Vec<&str> = coords.split(',').collect();
        if parts.len() >= 2 {
            let lat = parts[0].trim();
            let lon = parts[1].trim();
            if lat.parse::<f64>().is_ok() && lon.parse::<f64>().is_ok() {
                let q = percent_encode(&format!("{lat},{lon}"));
                return ParsedCodePayload::Geo {
                    lat: lat.to_string(),
                    lon: lon.to_string(),
                    maps_url: format!("https://www.google.com/maps/search/?api=1&query={q}"),
                };
            }
        }
    }

    // 7. otpauth://totp/Issuer:Account?secret=...&issuer=...
    if let Some(rest) = trimmed.strip_prefix("otpauth://") {
        let after_type = rest.split_once('/').map(|(_, r)| r).unwrap_or(rest);
        let (label_raw, query) = after_type.split_once('?').unwrap_or((after_type, ""));
        let label = label_raw.replace("%20", " ").replace("%3A", ":").replace("%40", "@");
        let mut issuer = String::new();
        let mut account = label.clone();
        if let Some((iss, acc)) = label.split_once(':') {
            issuer = iss.trim().to_string();
            account = acc.trim().to_string();
        }
        for kv in query.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                if k.eq_ignore_ascii_case("issuer") && issuer.is_empty() {
                    issuer = v.replace("%20", " ");
                }
            }
        }
        return ParsedCodePayload::OtpAuth { issuer, account };
    }

    ParsedCodePayload::PlainText {
        text: trimmed.to_string(),
    }
}

fn split_wifi_fields(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            cur.push(c);
            if let Some(next) = chars.next() {
                cur.push(next);
            }
        } else if c == ';' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn unescape_wifi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_url_email_and_colors() {
        let e1 = detect_entities("Visit https://github.com/SulkBash/ScreenToSearch for details.");
        assert_eq!(e1.url.as_deref(), Some("https://github.com/SulkBash/ScreenToSearch"));
        assert!(e1.email.is_none());

        let e2 = detect_entities("Check docs at github.com/rust-lang/rust or mail dev@example.com!");
        assert_eq!(e2.url.as_deref(), Some("https://github.com/rust-lang/rust"));
        assert_eq!(e2.email.as_deref(), Some("dev@example.com"));

        let e3 = detect_entities("Primary accent #4370C4 on dark bg");
        let c3 = e3.color.expect("hex color");
        assert_eq!((c3.r, c3.g, c3.b), (0x43, 0x70, 0xC4));
        assert_eq!(c3.hex, "#4370C4");

        let e4 = detect_entities("color: rgb(38, 134, 88);");
        let c4 = e4.color.expect("rgb color");
        assert_eq!(c4.hex, "#268658");

        let e5 = detect_entities("background: hsl(120, 100%, 50%)");
        let c5 = e5.color.expect("hsl color");
        assert_eq!((c5.r, c5.g, c5.b), (0, 255, 0));

        // Short hex #F80
        let e6 = detect_entities("badge #f80");
        let c6 = e6.color.expect("short hex");
        assert_eq!((c6.r, c6.g, c6.b), (255, 136, 0));

        // Should NOT falsely detect version numbers or filenames as URLs
        let e7 = detect_entities("version 1.2.3 in main.cpp");
        assert!(e7.url.is_none());
    }

    #[test]
    fn parses_structured_qr_payloads() {
        let wifi = parse_code_payload(r"WIFI:T:WPA;S:Coffee\;Shop;P:latte\:123;H:false;;", BarcodeKind::QrCode);
        assert_eq!(
            wifi,
            ParsedCodePayload::Wifi {
                ssid: "Coffee;Shop".into(),
                password: "latte:123".into(),
                auth: "WPA".into(),
                hidden: false,
            }
        );

        let vcard = parse_code_payload(
            "BEGIN:VCARD\nVERSION:3.0\nFN:Ada Lovelace\nORG:Analytical Engine\nEMAIL:ada@example.org\nTEL:+44123456\nEND:VCARD",
            BarcodeKind::QrCode,
        );
        match vcard {
            ParsedCodePayload::VCard { name, email, phone, org } => {
                assert_eq!(name, "Ada Lovelace");
                assert_eq!(email.as_deref(), Some("ada@example.org"));
                assert_eq!(phone.as_deref(), Some("+44123456"));
                assert_eq!(org.as_deref(), Some("Analytical Engine"));
            }
            other => panic!("unexpected: {other:?}"),
        }

        let geo = parse_code_payload("geo:37.7749,-122.4194", BarcodeKind::QrCode);
        assert!(geo.open_url().unwrap().contains("37.7749"));

        let mail = parse_code_payload("mailto:hello@example.com?subject=Hi%20there", BarcodeKind::QrCode);
        assert_eq!(mail.preview_text(), "hello@example.com — Hi there");

        let otp = parse_code_payload("otpauth://totp/GitHub:octocat?secret=JBSWY3DPEHPK3PXP", BarcodeKind::QrCode);
        assert_eq!(otp.preview_text(), "GitHub (octocat)");
    }
}
