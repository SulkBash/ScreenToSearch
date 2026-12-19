use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use serde::Deserialize;
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::win_util::to_wide;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/SulkBash/ScreenToSearch/releases/latest";

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub html_url: String,
    pub sums_url: Option<String>,
    pub setup_url: Option<String>,
    pub zip_url: Option<String>,
}

#[derive(Debug, Clone)]
pub enum UpdateCheckResult {
    UpToDate(String),
    Available(ReleaseInfo),
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

pub fn check_latest_release() -> Result<UpdateCheckResult, String> {
    let body = http_get_bytes(LATEST_RELEASE_API)?;
    let rel: GhRelease =
        serde_json::from_slice(&body).map_err(|e| format!("Invalid release JSON: {e}"))?;
    let latest = rel.tag_name.trim().trim_start_matches('v').to_string();
    if !is_newer_version(CURRENT_VERSION, &latest) {
        return Ok(UpdateCheckResult::UpToDate(latest));
    }
    let find_asset = |name: &str| -> Option<String> {
        rel.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
            .map(|a| a.browser_download_url.clone())
    };
    Ok(UpdateCheckResult::Available(ReleaseInfo {
        version: latest,
        html_url: rel.html_url,
        sums_url: find_asset("SHA256SUMS.txt"),
        setup_url: find_asset("ScreenToSearch-Setup-win-x64.exe"),
        zip_url: find_asset("ScreenToSearch-win-x64.zip"),
    }))
}

/// Downloads the latest Windows release, strictly verifies its SHA-256 digest against
/// `SHA256SUMS.txt`, and launches the verified installer or portable swap script.
pub fn download_and_apply_update(info: &ReleaseInfo) -> Result<(), String> {
    let sums_url = info
        .sums_url
        .as_deref()
        .ok_or_else(|| "Release is missing SHA256SUMS.txt; refusing unverified update.".to_string())?;
    let sums_bytes = http_get_bytes(sums_url)?;
    let sums_text =
        String::from_utf8(sums_bytes).map_err(|_| "SHA256SUMS.txt is not valid UTF-8.".to_string())?;

    let exe_path = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| "Unable to determine installation directory.".to_string())?;
    let is_installer_install = exe_dir.join("unins000.exe").is_file();

    let (asset_name, download_url, is_setup) = if is_installer_install && info.setup_url.is_some() {
        (
            "ScreenToSearch-Setup-win-x64.exe",
            info.setup_url.as_deref().unwrap(),
            true,
        )
    } else if let Some(zip_url) = info.zip_url.as_deref() {
        ("ScreenToSearch-win-x64.zip", zip_url, false)
    } else if let Some(setup_url) = info.setup_url.as_deref() {
        ("ScreenToSearch-Setup-win-x64.exe", setup_url, true)
    } else {
        return Err("No Windows update asset found in this release.".into());
    };

    let expected_hash = expected_sha256_for(&sums_text, asset_name)
        .ok_or_else(|| format!("SHA256SUMS.txt has no entry for {asset_name}."))?;

    let payload = http_get_bytes(download_url)?;
    let actual_hash = sha256_hex(&payload);
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return Err(format!(
            "SHA-256 verification failed for {asset_name} (expected {expected_hash}, got {actual_hash})."
        ));
    }

    let stage_dir = std::env::temp_dir().join(format!("ScreenToSearch-Update-{}", info.version));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| format!("Create temp dir: {e}"))?;
    let asset_path = stage_dir.join(asset_name);
    fs::write(&asset_path, &payload).map_err(|e| format!("Write {asset_name}: {e}"))?;

    if is_setup {
        Command::new(&asset_path)
            .args([
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/CLOSEAPPLICATIONS",
                "/RESTARTAPPLICATIONS",
            ])
            .spawn()
            .map_err(|e| format!("Launch verified installer: {e}"))?;
        return Ok(());
    }

    // Portable zip update: wait for current PID to exit, extract verified zip, relaunch exe.
    let pid = std::process::id();
    let script_path = stage_dir.join("apply-update.ps1");
    let script = build_portable_update_script(
        pid,
        &asset_path,
        &stage_dir.join("extracted"),
        exe_dir,
        &exe_path,
    );
    fs::write(&script_path, script).map_err(|e| format!("Write updater script: {e}"))?;
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| format!("Launch portable updater: {e}"))?;
    Ok(())
}

fn build_portable_update_script(
    pid: u32,
    zip_path: &PathBuf,
    extract_dir: &PathBuf,
    target_dir: &std::path::Path,
    exe_path: &std::path::Path,
) -> String {
    let esc = |p: &std::path::Path| p.display().to_string().replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
         for ($i = 0; $i -lt 60; $i++) {{\r\n\
           if (-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{ break }}\r\n\
           Start-Sleep -Milliseconds 250\r\n\
         }}\r\n\
         Expand-Archive -Path '{}' -DestinationPath '{}' -Force\r\n\
         Copy-Item -Path (Join-Path '{}' '*') -Destination '{}' -Recurse -Force\r\n\
         Start-Process -FilePath '{}'\r\n\
         Start-Sleep -Seconds 2\r\n\
         Remove-Item -Path '{}' -Recurse -Force -ErrorAction SilentlyContinue\r\n",
        esc(zip_path),
        esc(extract_dir),
        esc(extract_dir),
        esc(target_dir),
        esc(exe_path),
        esc(zip_path.parent().unwrap_or(extract_dir)),
    )
}

pub fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let clean = s.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

pub fn expected_sha256_for(sums_text: &str, filename: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name_raw = parts.next()?;
        let name = name_raw.trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && name.eq_ignore_ascii_case(filename)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Pure-Rust FIPS 180-4 SHA-256 hex digest (zero external crates).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(out, "{word:08x}");
    }
    out
}

fn split_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("Only HTTPS URLs are allowed for updates: {url}"))?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| "Invalid port")?),
        None => (host_port, 443),
    };
    if host.is_empty() {
        return Err("Empty host in update URL".into());
    }
    Ok((host.to_string(), port, path.to_string()))
}

fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let (host, port, path) = split_https_url(url)?;
    let ua = to_wide(&format!("ScreenToSearch/{CURRENT_VERSION}"));
    let host_w = to_wide(&host);
    let verb_w = to_wide("GET");
    let path_w = to_wide(&path);
    let headers_w = to_wide("Accept: application/vnd.github+json\r\n");

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }

        let res = (|| -> Result<Vec<u8>, String> {
            let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
            if conn.is_null() {
                return Err(format!("WinHttpConnect failed for {host}"));
            }
            let inner = (|| -> Result<Vec<u8>, String> {
                let req = WinHttpOpenRequest(
                    conn,
                    PCWSTR(verb_w.as_ptr()),
                    PCWSTR(path_w.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    WINHTTP_FLAG_SECURE,
                );
                if req.is_null() {
                    return Err("WinHttpOpenRequest failed".into());
                }
                let body_res = (|| -> Result<Vec<u8>, String> {
                    WinHttpSendRequest(
                        req,
                        Some(&headers_w[..headers_w.len() - 1]),
                        None,
                        0,
                        0,
                        0,
                    )
                    .map_err(|e| format!("Network request failed: {e}"))?;
                    WinHttpReceiveResponse(req, std::ptr::null_mut())
                        .map_err(|e| format!("Network response failed: {e}"))?;

                    let mut status: u32 = 0;
                    let mut status_len = std::mem::size_of::<u32>() as u32;
                    WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        PCWSTR::null(),
                        Some(&mut status as *mut _ as *mut _),
                        &mut status_len,
                        std::ptr::null_mut(),
                    )
                    .map_err(|e| format!("Status query failed: {e}"))?;
                    if status != 200 {
                        return Err(format!("HTTP {status} from {host}"));
                    }

                    let mut out = Vec::new();
                    let mut buf = [0u8; 16384];
                    loop {
                        let mut read = 0u32;
                        WinHttpReadData(req, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read)
                            .map_err(|e| format!("Read failed: {e}"))?;
                        if read == 0 {
                            break;
                        }
                        out.extend_from_slice(&buf[..read as usize]);
                    }
                    Ok(out)
                })();
                let _ = WinHttpCloseHandle(req);
                body_res
            })();
            let _ = WinHttpCloseHandle(conn);
            inner
        })();
        let _ = WinHttpCloseHandle(session);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_semver_and_sha256sums() {
        assert!(is_newer_version("0.9.1", "0.10.0"));
        assert!(is_newer_version("0.9.1", "1.0.0"));
        assert!(!is_newer_version("0.9.1", "0.9.1"));
        assert!(!is_newer_version("1.0.0", "0.9.9"));

        let sums = "\
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  ScreenToSearch-win-x64.zip\n\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *ScreenToSearch-Setup-win-x64.exe\n";
        assert_eq!(
            expected_sha256_for(sums, "ScreenToSearch-win-x64.zip").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            expected_sha256_for(sums, "ScreenToSearch-Setup-win-x64.exe").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert!(expected_sha256_for(sums, "missing.zip").is_none());
    }
}
