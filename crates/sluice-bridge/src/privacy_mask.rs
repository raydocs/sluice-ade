//! Deterministic, single-pass, reversible local privacy masking with 24-hex (96-bit) HMAC-SHA256
//! placeholders (`«<PREFIX>_<24-hex>»`), ported cleanly from `sluice-desktop/server/privacy-mask.mjs`.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MAX_PLACEHOLDER_BYTES: usize = 64;
const PLACEHOLDER_OPEN: char = '«';
const PLACEHOLDER_CLOSE: char = '»';

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskMapping {
    pub placeholder: String,
    pub kind: String,
    pub preview: String,
}

#[derive(Debug, Clone)]
struct Span {
    start: usize,
    end: usize,
    raw: String,
    kind: &'static str,
    prefix: &'static str,
    priority: u8,
}

#[derive(Debug, Clone)]
pub struct SessionMasker {
    salt: [u8; 32],
    raw_to_placeholder: HashMap<String, MaskMapping>,
    placeholder_to_raw: HashMap<String, String>,
    custom_terms: Vec<String>,
    extra_secrets: Vec<String>,
    masked_count: usize,
}

impl SessionMasker {
    pub fn new(salt: [u8; 32], custom_terms: Vec<String>, extra_secrets: Vec<String>) -> Self {
        let mut normalized_terms: Vec<String> = custom_terms
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| t.chars().count() >= 2 && !t.chars().any(|c| c.is_control() || c == '«' || c == '»'))
            .collect();
        normalized_terms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        normalized_terms.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        let mut seen_secrets = HashSet::new();
        let mut normalized_secrets = Vec::new();
        for s in extra_secrets {
            let trimmed = s.trim().to_string();
            if trimmed.len() >= 4
                && trimmed.len() <= 512
                && !trimmed.chars().any(|c| c.is_control() || c == '«' || c == '»')
                && seen_secrets.insert(trimmed.clone())
            {
                normalized_secrets.push(trimmed);
            }
        }
        normalized_secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        Self {
            salt,
            raw_to_placeholder: HashMap::new(),
            placeholder_to_raw: HashMap::new(),
            custom_terms: normalized_terms,
            extra_secrets: normalized_secrets,
            masked_count: 0,
        }
    }

    pub fn from_hex_salt(salt_hex: &str, custom_terms: Vec<String>, extra_secrets: Vec<String>) -> Self {
        let salt = decode_salt_hex(salt_hex).unwrap_or_else(random_salt);
        Self::new(salt, custom_terms, extra_secrets)
    }

    pub fn add_extra_secrets(&mut self, secrets: &[String]) {
        let mut seen: HashSet<String> = self.extra_secrets.iter().cloned().collect();
        let mut changed = false;
        for s in secrets {
            let trimmed = s.trim();
            if trimmed.len() >= 4
                && trimmed.len() <= 512
                && !trimmed.chars().any(|c| c.is_control() || c == '«' || c == '»')
                && seen.insert(trimmed.to_string())
            {
                self.extra_secrets.push(trimmed.to_string());
                changed = true;
            }
        }
        if changed {
            self.extra_secrets
                .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        }
    }

    pub fn salt_hex(&self) -> String {
        hex::encode(self.salt)
    }

    pub fn masked_count(&self) -> usize {
        self.masked_count
    }

    pub fn mappings(&self) -> Vec<MaskMapping> {
        self.raw_to_placeholder.values().cloned().collect()
    }

    pub fn snapshot_map(&self) -> HashMap<String, String> {
        self.placeholder_to_raw.clone()
    }

    pub fn mask_text(&mut self, input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        let spans = self.collect_spans(input);
        if spans.is_empty() {
            return input.to_string();
        }
        let mut out = String::with_capacity(input.len());
        let mut cursor = 0;
        for span in spans {
            out.push_str(&input[cursor..span.start]);
            let placeholder = self.register_match(&span.raw, span.kind, span.prefix);
            out.push_str(&placeholder);
            cursor = span.end;
        }
        out.push_str(&input[cursor..]);
        out
    }

    /// Mask sensitive values inside an outbound request JSON payload without corrupting protocol keys.
    pub fn mask_json(&mut self, value: &mut Value) -> usize {
        let before = self.masked_count;
        self.mask_json_inner(value, None);
        self.masked_count.saturating_sub(before)
    }

    fn mask_json_inner(&mut self, value: &mut Value, parent_key: Option<&str>) {
        match value {
            Value::String(text) => {
                if let Some(key) = parent_key
                    && is_non_content_key(key)
                {
                    return;
                }
                let masked = self.mask_text(text);
                if masked != *text {
                    *text = masked;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.mask_json_inner(item, None);
                }
            }
            Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    self.mask_json_inner(v, Some(k.as_str()));
                }
            }
            _ => {}
        }
    }

    pub fn restore_text(&self, input: &str) -> String {
        restore_with_map(&self.placeholder_to_raw, input)
    }

    fn register_match(&mut self, raw: &str, kind: &'static str, prefix: &'static str) -> String {
        self.masked_count += 1;
        let key = format!("{kind}\0{raw}");
        if let Some(existing) = self.raw_to_placeholder.get(&key) {
            return existing.placeholder.clone();
        }
        let digest = hmac_sha256_hex24(&self.salt, &key);
        let placeholder = format!("{PLACEHOLDER_OPEN}{prefix}_{digest}{PLACEHOLDER_CLOSE}");
        self.placeholder_to_raw
            .entry(placeholder.clone())
            .or_insert_with(|| raw.to_string());
        self.raw_to_placeholder.insert(
            key,
            MaskMapping {
                placeholder: placeholder.clone(),
                kind: kind.to_string(),
                preview: redact_preview(raw, kind),
            },
        );
        placeholder
    }

    fn collect_spans(&self, input: &str) -> Vec<Span> {
        let existing = find_existing_placeholders(input);
        let mut candidates: Vec<Span> = Vec::new();

        collect_bearer_tokens(input, &existing, &mut candidates);
        collect_prefixed_secrets(input, &existing, &mut candidates);
        collect_telegram_tokens(input, &existing, &mut candidates);
        collect_private_ips(input, &existing, &mut candidates);
        collect_email_candidates(input, &existing, &mut candidates);

        for secret in &self.extra_secrets {
            let mut from = 0;
            while from < input.len() {
                let Some(rel) = input[from..].find(secret.as_str()) else {
                    break;
                };
                let start = from + rel;
                let end = start + secret.len();
                if !overlaps_any(start, end, &existing) {
                    candidates.push(Span {
                        start,
                        end,
                        raw: input[start..end].to_string(),
                        kind: "api_key",
                        prefix: "SECRET_KEY",
                        priority: 0,
                    });
                }
                from = next_char_boundary(input, start);
            }
        }

        if !self.custom_terms.is_empty() {
            let lower = input.to_lowercase();
            // Only scan directly on `input` when byte offsets align (pure ASCII or matching char lengths).
            if lower.len() == input.len() {
                for term in &self.custom_terms {
                    let term_lower = term.to_lowercase();
                    let mut from = 0;
                    while from < lower.len() {
                        let Some(rel) = lower[from..].find(&term_lower) else {
                            break;
                        };
                        let start = from + rel;
                        let end = start + term_lower.len();
                        if input.is_char_boundary(start)
                            && input.is_char_boundary(end)
                            && !overlaps_any(start, end, &existing)
                        {
                            candidates.push(Span {
                                start,
                                end,
                                raw: input[start..end].to_string(),
                                kind: "custom",
                                prefix: "CUSTOM_TERM",
                                priority: 1,
                            });
                        }
                        from = next_char_boundary(&lower, start);
                    }
                }
            }
        }

        if candidates.is_empty() {
            return Vec::new();
        }

        candidates.sort_by(|a, b| {
            a.start
                .cmp(&b.start)
                .then_with(|| (b.end - b.start).cmp(&(a.end - a.start)))
                .then_with(|| a.priority.cmp(&b.priority))
                .then_with(|| a.prefix.cmp(b.prefix))
        });

        let mut selected: Vec<Span> = Vec::new();
        for c in candidates {
            if let Some(prev) = selected.last_mut() {
                if c.start >= prev.end {
                    selected.push(c);
                } else if c.end > prev.end {
                    prev.end = c.end;
                    prev.raw = input[prev.start..prev.end].to_string();
                    if c.priority < prev.priority {
                        prev.kind = c.kind;
                        prev.prefix = c.prefix;
                        prev.priority = c.priority;
                    }
                }
            } else {
                selected.push(c);
            }
        }
        selected
    }
}

/// Restores masked placeholders (`«KIND_24HEX»`) across arbitrary byte chunks (including SSE streams
/// where placeholders may be split across packet boundaries or UTF-8 multi-byte boundaries).
#[derive(Debug, Clone)]
pub struct StreamingUnmasker {
    map: HashMap<String, String>,
    pending: Vec<u8>,
}

impl StreamingUnmasker {
    pub fn new(map: HashMap<String, String>) -> Self {
        Self {
            map,
            pending: Vec::new(),
        }
    }

    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<u8> {
        if self.map.is_empty() && self.pending.is_empty() {
            return chunk.to_vec();
        }
        self.pending.extend_from_slice(chunk);
        let valid_up_to = utf8_valid_prefix_len(&self.pending);
        if valid_up_to == 0 {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&self.pending[..valid_up_to]).into_owned();
        let hold_from = find_incomplete_placeholder_start(&text);
        let emit_bytes_len = hold_from;
        let emit_text = &text[..emit_bytes_len];
        let restored = restore_with_map(&self.map, emit_text);
        self.pending.drain(..emit_bytes_len);
        restored.into_bytes()
    }

    pub fn finish(&mut self) -> Vec<u8> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let tail = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        restore_with_map(&self.map, &tail).into_bytes()
    }
}

pub fn restore_with_map(map: &HashMap<String, String>, input: &str) -> String {
    if input.is_empty() || map.is_empty() {
        return input.to_string();
    }
    let spans = find_existing_placeholders(input);
    if spans.is_empty() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    for (start, end) in spans {
        out.push_str(&input[cursor..start]);
        let tok = &input[start..end];
        if let Some(raw) = map.get(tok) {
            out.push_str(raw);
        } else {
            out.push_str(tok);
        }
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

pub fn random_salt() -> [u8; 32] {
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let mut out = [0u8; 32];
    out[..16].copy_from_slice(a.as_bytes());
    out[16..].copy_from_slice(b.as_bytes());
    out
}

fn decode_salt_hex(hex_str: &str) -> Option<[u8; 32]> {
    let bytes = hex::decode(hex_str.trim()).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Some(arr)
}

fn hmac_sha256_hex24(key: &[u8; 32], message: &str) -> String {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message.as_bytes());
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let full = hex::encode(outer.finalize());
    full[..24].to_string()
}

fn is_non_content_key(key: &str) -> bool {
    matches!(
        key,
        "model" | "role" | "type" | "id" | "tool_use_id" | "media_type" | "stop_reason" | "object" | "status"
    )
}

fn utf8_valid_prefix_len(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(err) => {
            if err.error_len().is_none() {
                err.valid_up_to()
            } else {
                bytes.len()
            }
        }
    }
}

fn find_incomplete_placeholder_start(text: &str) -> usize {
    let Some(open_idx) = text.rfind(PLACEHOLDER_OPEN) else {
        return text.len();
    };
    let tail = &text[open_idx..];
    if tail.contains(PLACEHOLDER_CLOSE) || tail.len() > MAX_PLACEHOLDER_BYTES {
        text.len()
    } else {
        open_idx
    }
}

fn find_existing_placeholders(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let Some(rel_open) = text[from..].find(PLACEHOLDER_OPEN) else {
            break;
        };
        let start = from + rel_open;
        let after_open = start + PLACEHOLDER_OPEN.len_utf8();
        let Some(rel_close) = text[after_open..].find(PLACEHOLDER_CLOSE) else {
            break;
        };
        let body = &text[after_open..after_open + rel_close];
        let end = after_open + rel_close + PLACEHOLDER_CLOSE.len_utf8();
        if is_placeholder_body(body) {
            spans.push((start, end));
            from = end;
        } else {
            from = after_open;
        }
    }
    spans
}

fn is_placeholder_body(body: &str) -> bool {
    let Some((prefix, digest)) = body.rsplit_once('_') else {
        return false;
    };
    !prefix.is_empty()
        && prefix.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        && digest.len() == 24
        && digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn overlaps_any(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|&(r_start, r_end)| start < r_end && end > r_start)
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut next = idx + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn collect_bearer_tokens(input: &str, existing: &[(usize, usize)], candidates: &mut Vec<Span>) {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i + 7 < bytes.len() {
        if input[i..].len() >= 6
            && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
            && (i == 0 || !is_word_byte(bytes[i - 1]))
        {
            let mut j = i + 6;
            if j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                let token_start = j;
                while j < bytes.len()
                    && (bytes[j].is_ascii_alphanumeric()
                        || matches!(bytes[j], b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-'))
                {
                    j += 1;
                }
                if j - token_start >= 16 && (j == bytes.len() || !is_word_byte(bytes[j])) {
                    if !overlaps_any(token_start, j, existing) {
                        candidates.push(Span {
                            start: token_start,
                            end: j,
                            raw: input[token_start..j].to_string(),
                            kind: "api_key",
                            prefix: "SECRET_KEY",
                            priority: 0,
                        });
                    }
                    i = j;
                    continue;
                }
            }
        }
        i = next_char_boundary(input, i);
    }
}

fn collect_prefixed_secrets(input: &str, existing: &[(usize, usize)], candidates: &mut Vec<Span>) {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !input.is_char_boundary(i) {
            i += 1;
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            i = next_char_boundary(input, i);
            continue;
        }
        let rest = &input[i..];
        let matched_len = if rest.starts_with("sk-ant-") || rest.starts_with("sk-proj-") {
            let prefix_len = if rest.starts_with("sk-ant-") { 7 } else { 8 };
            let mut end = i + prefix_len;
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            (end - (i + prefix_len) >= 8).then_some(end - i)
        } else if rest.starts_with("sk-") {
            let mut end = i + 3;
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            (end - (i + 3) >= 12).then_some(end - i)
        } else if rest.starts_with("ghp_") || rest.starts_with("gho_") || rest.starts_with("ghu_") {
            let mut end = i + 4;
            while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                end += 1;
            }
            (end - (i + 4) >= 12 && (end == bytes.len() || !is_token_byte(bytes[end]))).then_some(end - i)
        } else if (rest.starts_with("xox")
            && bytes
                .get(i + 3)
                .is_some_and(|b| matches!(b, b'b' | b'a' | b'p' | b'r' | b's'))
            && bytes.get(i + 4) == Some(&b'-'))
            || rest.starts_with("xapp-")
        {
            let mut end = i + 5;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-') {
                end += 1;
            }
            (end - (i + 5) >= 10 && (end == bytes.len() || bytes[end] != b'_')).then_some(end - i)
        } else if rest.starts_with("AKIA")
            && bytes
                .get(i + 4..i + 20)
                .is_some_and(|s| s.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
            && bytes.get(i + 20).is_none_or(|b| !is_token_byte(*b))
        {
            Some(20)
        } else {
            None
        };

        if let Some(len) = matched_len {
            let end = i + len;
            if !overlaps_any(i, end, existing) {
                candidates.push(Span {
                    start: i,
                    end,
                    raw: input[i..end].to_string(),
                    kind: "api_key",
                    prefix: "SECRET_KEY",
                    priority: 0,
                });
            }
            i = end;
        } else {
            i = next_char_boundary(input, i);
        }
    }
}

fn collect_telegram_tokens(input: &str, existing: &[(usize, usize)], candidates: &mut Vec<Span>) {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_digit()) {
            let mut d = i;
            while d < bytes.len() && bytes[d].is_ascii_digit() {
                d += 1;
            }
            let digits = d - i;
            if (8..=10).contains(&digits) && bytes.get(d) == Some(&b':') {
                let tok_start = d + 1;
                if tok_start + 35 <= bytes.len()
                    && bytes[tok_start..tok_start + 35].iter().all(|&b| is_token_byte(b))
                    && bytes.get(tok_start + 35).is_none_or(|&b| !is_token_byte(b))
                {
                    let end = tok_start + 35;
                    if !overlaps_any(i, end, existing) {
                        candidates.push(Span {
                            start: i,
                            end,
                            raw: input[i..end].to_string(),
                            kind: "api_key",
                            prefix: "SECRET_KEY",
                            priority: 0,
                        });
                    }
                    i = end;
                    continue;
                }
            }
            i = d;
        } else {
            i = next_char_boundary(input, i);
        }
    }
}

fn collect_private_ips(input: &str, existing: &[(usize, usize)], candidates: &mut Vec<Span>) {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !is_word_byte(bytes[i - 1])) {
            let mut end = i;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                end += 1;
            }
            if end < bytes.len() && is_word_byte(bytes[end]) {
                i = end;
                continue;
            }
            let slice = &input[i..end];
            if is_rfc1918_ipv4(slice) && !overlaps_any(i, end, existing) {
                candidates.push(Span {
                    start: i,
                    end,
                    raw: slice.to_string(),
                    kind: "private_ip",
                    prefix: "PRIVATE_IP",
                    priority: 0,
                });
                i = end;
                continue;
            }
            i = end;
        } else {
            i = next_char_boundary(input, i);
        }
    }
}

fn is_rfc1918_ipv4(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(a) = parts.next().and_then(parse_octet) else {
        return false;
    };
    let Some(b) = parts.next().and_then(parse_octet) else {
        return false;
    };
    let Some(_c) = parts.next().and_then(parse_octet) else {
        return false;
    };
    let Some(_d) = parts.next().and_then(parse_octet) else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b))
}

fn parse_octet(part: &str) -> Option<u8> {
    if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u8>().ok()
}

fn collect_email_candidates(input: &str, existing: &[(usize, usize)], candidates: &mut Vec<Span>) {
    let bytes = input.as_bytes();
    let mut search_from = 0;
    while search_from < bytes.len() {
        let Some(rel_at) = input[search_from..].find('@') else {
            break;
        };
        let at_idx = search_from + rel_at;
        search_from = at_idx + 1;

        let mut local_start = at_idx;
        let mut steps = 0;
        while local_start > 0
            && steps < 64
            && (is_word_byte(bytes[local_start - 1]) || matches!(bytes[local_start - 1], b'.' | b'%' | b'+' | b'-'))
        {
            local_start -= 1;
            steps += 1;
        }
        if local_start > 0
            && (is_word_byte(bytes[local_start - 1]) || matches!(bytes[local_start - 1], b'.' | b'%' | b'+' | b'-'))
        {
            continue;
        }
        while local_start < at_idx && !is_word_byte(bytes[local_start]) {
            local_start += 1;
        }
        if local_start >= at_idx || (local_start > 0 && is_word_byte(bytes[local_start - 1])) {
            continue;
        }

        let mut domain_end = at_idx + 1;
        let mut d_steps = 0;
        while domain_end < bytes.len()
            && d_steps < 253
            && (bytes[domain_end].is_ascii_alphanumeric() || matches!(bytes[domain_end], b'.' | b'-'))
        {
            domain_end += 1;
            d_steps += 1;
        }
        while domain_end > at_idx + 1 && matches!(bytes[domain_end - 1], b'.' | b'-') {
            domain_end -= 1;
        }
        if domain_end <= at_idx + 3 || (domain_end < bytes.len() && is_word_byte(bytes[domain_end])) {
            continue;
        }
        let domain = &input[at_idx + 1..domain_end];
        let Some(last_dot) = domain.rfind('.') else {
            continue;
        };
        if last_dot == 0 || last_dot >= domain.len() - 2 {
            continue;
        }
        let tld = &domain[last_dot + 1..];
        if !(2..=24).contains(&tld.len()) || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        if domain.contains("..") || domain.starts_with('.') || domain.starts_with('-') {
            continue;
        }
        if !overlaps_any(local_start, domain_end, existing) {
            candidates.push(Span {
                start: local_start,
                end: domain_end,
                raw: input[local_start..domain_end].to_string(),
                kind: "email",
                prefix: "EMAIL",
                priority: 0,
            });
        }
    }
}

fn redact_preview(raw: &str, kind: &str) -> String {
    match kind {
        "email" => {
            let (local, domain) = raw.split_once('@').unwrap_or((raw, ""));
            let head: String = local.chars().take(2).collect();
            let tld = domain.rsplit('.').next().filter(|_| domain.contains('.')).unwrap_or("");
            if tld.is_empty() {
                format!("{head}***@***")
            } else {
                format!("{head}***@***.{tld}")
            }
        }
        "private_ip" => {
            let parts: Vec<&str> = raw.split('.').collect();
            if parts.len() == 4 {
                format!("{}.{}.***.{}", parts[0], parts[1], parts[3])
            } else {
                "***.***".to_string()
            }
        }
        _ => {
            let chars: Vec<char> = raw.chars().collect();
            if chars.len() <= 6 {
                let first = chars.first().copied().unwrap_or('*');
                let last = chars.last().copied().unwrap_or('*');
                format!("{first}***{last}")
            } else if chars.len() <= 12 {
                let head: String = chars[..2].iter().collect();
                let tail: String = chars[chars.len() - 2..].iter().collect();
                format!("{head}***{tail}")
            } else {
                let head: String = chars[..6].iter().collect();
                let tail: String = chars[chars.len() - 4..].iter().collect();
                format!("{head}***{tail}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_secrets_ips_emails_and_restores_deterministically() {
        let salt = [7u8; 32];
        let mut masker = SessionMasker::new(salt, vec!["ProjectOrion".into()], vec!["my-super-gateway-key".into()]);
        let raw = "Connect 10.24.1.8 and 192.168.10.22 using sk-ant-secret12345678, alice@acme.dev, ProjectOrion, my-super-gateway-key.";
        let masked = masker.mask_text(raw);
        assert!(!masked.contains("10.24.1.8"));
        assert!(!masked.contains("192.168.10.22"));
        assert!(!masked.contains("sk-ant-secret12345678"));
        assert!(!masked.contains("alice@acme.dev"));
        assert!(!masked.contains("ProjectOrion"));
        assert!(!masked.contains("my-super-gateway-key"));
        assert_eq!(masker.masked_count(), 6);
        // Re-masking already masked text is idempotent on placeholders.
        let remasked = masker.mask_text(&masked);
        assert_eq!(remasked, masked);
        assert_eq!(masker.restore_text(&masked), raw);
    }

    #[test]
    fn streaming_unmasker_handles_split_placeholders_and_utf8() {
        let mut masker = SessionMasker::new([3u8; 32], vec![], vec![]);
        let original = "Server IP is 10.0.1.42 and token sk-proj-abcdef1234567890 — 完成";
        let masked = masker.mask_text(original);
        assert!(masked.contains("«PRIVATE_IP_"));
        assert!(masked.contains("«SECRET_KEY_"));

        for chunk_size in [1, 2, 5, 13] {
            let mut stream = StreamingUnmasker::new(masker.snapshot_map());
            let mut out = Vec::new();
            for piece in masked.as_bytes().chunks(chunk_size) {
                out.extend_from_slice(&stream.push_bytes(piece));
            }
            out.extend_from_slice(&stream.finish());
            assert_eq!(String::from_utf8(out).expect("utf8"), original);
        }
    }

    #[test]
    fn masks_json_content_without_touching_model_field() {
        let mut masker = SessionMasker::new([9u8; 32], vec![], vec![]);
        let mut payload = json!({
            "model": "anthropic/claude-sonnet-4-6",
            "messages": [
                { "role": "user", "content": "ping 172.16.4.9 with ghp_abcdef1234567890" }
            ]
        });
        let count = masker.mask_json(&mut payload);
        assert_eq!(count, 2);
        assert_eq!(payload["model"], "anthropic/claude-sonnet-4-6");
        let content = payload["messages"][0]["content"].as_str().expect("str");
        assert!(!content.contains("172.16.4.9"));
        assert!(!content.contains("ghp_abcdef1234567890"));
        assert_eq!(
            masker.restore_text(content),
            "ping 172.16.4.9 with ghp_abcdef1234567890"
        );
    }
}
