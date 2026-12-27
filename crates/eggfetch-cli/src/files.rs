//! Private output filename and file-creation policy.

use std::path::PathBuf;

use anyhow::{Context, Result};

/// Reduce a server-supplied filename to a safe single path component.
///
/// Strips any directory components (`/` and `\\`, including Windows
/// separators), then rejects empty names, `.`, and `..` so a hostile
/// `Content-Disposition` cannot traverse out of the working directory.
pub(crate) fn sanitize_filename(name: &str) -> Option<String> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('\0')
        || is_windows_reserved_name(name)
    {
        return None;
    }
    Some(name.to_owned())
}

pub(super) fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn parse_content_disposition_params(input: &str) -> Vec<(String, String)> {
    let bytes = input.as_bytes();
    let mut params = Vec::new();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b';' {
        i += 1;
    }
    while i < bytes.len() {
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !matches!(bytes[i], b'=' | b';') {
            i += 1;
        }
        let name = input[name_start..i].trim().to_ascii_lowercase();
        if i >= bytes.len() || bytes[i] == b';' {
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let mut value = String::new();
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' if i + 1 < bytes.len() => {
                        if let Some(ch) = input[i + 1..].chars().next() {
                            value.push(ch);
                            i += 1 + ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    b'"' => {
                        i += 1;
                        break;
                    }
                    _ => {
                        if let Some(ch) = input[i..].chars().next() {
                            value.push(ch);
                            i += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                }
            }
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
            value
        } else {
            let value_start = i;
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
            input[value_start..i].trim().to_owned()
        };
        if !name.is_empty() {
            params.push((name, value));
        }
    }
    params
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut decoded = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            let hi = hex_digit(*input.get(i + 1)?)?;
            let lo = hex_digit(*input.get(i + 2)?)?;
            decoded.push((hi << 4) | lo);
            i += 3;
        } else {
            decoded.push(input[i]);
            i += 1;
        }
    }
    Some(decoded)
}

fn decode_rfc5987(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let charset = parts.next()?;
    let _language = parts.next()?;
    let encoded = parts.next()?;
    let bytes = percent_decode(encoded.as_bytes())?;
    if charset.eq_ignore_ascii_case("utf-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case("iso-8859-1") {
        Some(bytes.into_iter().map(char::from).collect())
    } else {
        None
    }
}

fn filename_from_content_disposition(value: &str) -> Option<String> {
    let mut filename = None;
    let mut extended = None;
    for (name, value) in parse_content_disposition_params(value) {
        match name.as_str() {
            "filename" if filename.is_none() => filename = Some(value),
            "filename*" if extended.is_none() => extended = Some(value),
            _ => {}
        }
    }
    if let Some(decoded) = extended.as_deref().and_then(decode_rfc5987) {
        if let Some(safe) = sanitize_filename(&decoded) {
            return Some(safe);
        }
    }
    filename.and_then(|name| sanitize_filename(&name))
}

pub(crate) fn derive_filename(response: &eggfetch_core::Response) -> Option<String> {
    if let Some(disp) = response.headers().get("content-disposition") {
        if let Ok(s) = disp.to_str() {
            if let Some(name) = filename_from_content_disposition(s) {
                return Some(name);
            }
        }
    }
    let path = response.url().path();
    sanitize_filename(path.rsplit('/').next().unwrap_or(path))
}

pub(crate) async fn create_output_file(
    path: &PathBuf,
    no_clobber: bool,
) -> Result<tokio::fs::File> {
    if no_clobber {
        // create_new maps to O_CREAT|O_EXCL so the check-and-create is
        // atomic; two concurrent invocations cannot both win.
        return tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .await
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    anyhow::Error::msg(format!(
                        "output file already exists: {} (remove --no-clobber to allow overwrite)",
                        path.display()
                    ))
                } else {
                    anyhow::Error::new(e)
                        .context(format!("failed to create output file: {}", path.display()))
                }
            });
    }
    tokio::fs::File::create(path)
        .await
        .with_context(|| format!("failed to create output file: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::filename_from_content_disposition;

    #[test]
    fn filename_prefers_rfc5987_and_decodes_percent_escapes() {
        assert_eq!(
            filename_from_content_disposition(
                "attachment; filename=\"fallback.txt\"; filename*=UTF-8''na%C3%AFve%20file.txt"
            )
            .as_deref(),
            Some("naïve file.txt")
        );
    }

    #[test]
    fn filename_handles_quoted_semicolons_and_escapes() {
        assert_eq!(
            filename_from_content_disposition(
                "attachment; FILENAME=\"semi;colon \\\"quoted\\\".txt\"; size=4"
            )
            .as_deref(),
            Some("semi;colon \"quoted\".txt")
        );
    }

    #[test]
    fn filename_accepts_case_insensitive_names_and_unquoted_values() {
        assert_eq!(
            filename_from_content_disposition("attachment; FileName=report.pdf; size=12")
                .as_deref(),
            Some("report.pdf")
        );
    }

    #[test]
    fn filename_falls_back_when_rfc5987_is_invalid() {
        assert_eq!(
            filename_from_content_disposition(
                "attachment; filename=fallback.txt; filename*=bogus''%ZZ"
            )
            .as_deref(),
            Some("fallback.txt")
        );
    }
}
