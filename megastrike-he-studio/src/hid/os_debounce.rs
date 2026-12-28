//! Linux `libinput` software button-debounce detection & quirk override helper.
//!
//! `libinput` automatically runs a 12-25 ms `button-debounce` plugin on every mouse,
//! which merges/drops high-CPS rapid & drag clicks (>40 CPS) even when the mouse's
//! own hardware debounce is 0 ms. Adding `ModelBouncingKeys=1` for the G6 HE 8K in
//! `/etc/libinput/local-overrides.quirks` instructs `libinput` to skip attaching the
//! button-debounce plugin to this mouse.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibinputDebounceState {
    /// Non-Linux OS or `libinput` not detected.
    NotApplicable,
    /// `libinput` is present and no G6 HE 8K `ModelBouncingKeys=1` override is installed.
    Active,
    /// Override was just written in this session — mouse needs unplug/replug (or session restart).
    DisabledPendingReplug,
    /// Override is already installed in `/etc/libinput/local-overrides.quirks`.
    Disabled,
}

#[cfg(target_os = "linux")]
const QUIRKS_PATH: &str = "/etc/libinput/local-overrides.quirks";
#[cfg(target_os = "linux")]
const MARKER_START: &str = "# >>> megastrike-he-studio-debounce >>>";
#[cfg(target_os = "linux")]
const MARKER_END: &str = "# <<< megastrike-he-studio-debounce <<<";

#[cfg(target_os = "linux")]
const QUIRK_BLOCK: &str = "\
# >>> megastrike-he-studio-debounce >>>
[Keychron G6 HE 8K Wired - Disable Debounce]
MatchUdevType=mouse
MatchBus=usb
MatchVendor=0x3434
MatchProduct=0xD09D
ModelBouncingKeys=1

[Keychron G6 HE 8K Wireless - Disable Debounce]
MatchUdevType=mouse
MatchBus=usb
MatchVendor=0x3434
MatchName=*Link*
ModelBouncingKeys=1

[Keychron G6 HE 8K Name - Disable Debounce]
MatchUdevType=mouse
MatchBus=usb
MatchVendor=0x3434
MatchName=*G6 HE*
ModelBouncingKeys=1
# <<< megastrike-he-studio-debounce <<<
";

#[cfg(target_os = "linux")]
fn libinput_present() -> bool {
    [
        "/usr/share/libinput",
        "/usr/lib/libinput.so.10",
        "/usr/lib64/libinput.so.10",
        "/usr/lib/x86_64-linux-gnu/libinput.so.10",
        "/usr/lib/aarch64-linux-gnu/libinput.so.10",
    ]
    .iter()
    .any(|p| std::path::Path::new(p).exists())
}

#[cfg(target_os = "linux")]
fn has_g6he_bouncing_quirk_text(text: &str) -> bool {
    if text.contains(MARKER_START) && text.contains("ModelBouncingKeys=1") {
        return true;
    }
    // Also recognize manual user overrides for Keychron G6 HE / all mice
    let mut in_matching_sec = false;
    let mut saw_vendor_or_mouse = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_matching_sec = true;
            saw_vendor_or_mouse = false;
            continue;
        }
        if !in_matching_sec {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("matchvendor=0x3434")
            || lower.contains("g6 he")
            || lower == "matchudevtype=mouse"
        {
            saw_vendor_or_mouse = true;
        }
        if saw_vendor_or_mouse && line == "ModelBouncingKeys=1" {
            return true;
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn strip_managed_block(existing: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in existing.lines() {
        if line.trim() == MARKER_START {
            skipping = true;
            continue;
        }
        if skipping {
            if line.trim() == MARKER_END {
                skipping = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    // Trim trailing excess blank lines cleanly
    let trimmed = out.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

pub fn detect_libinput_debounce() -> LibinputDebounceState {
    #[cfg(target_os = "linux")]
    {
        if !libinput_present() {
            return LibinputDebounceState::NotApplicable;
        }
        if let Ok(entries) = std::fs::read_dir("/etc/libinput") {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.extension().and_then(|e| e.to_str()) == Some("quirks") {
                    if let Ok(txt) = std::fs::read_to_string(&p) {
                        if has_g6he_bouncing_quirk_text(&txt) {
                            return LibinputDebounceState::Disabled;
                        }
                    }
                }
            }
        }
        LibinputDebounceState::Active
    }
    #[cfg(not(target_os = "linux"))]
    {
        LibinputDebounceState::NotApplicable
    }
}

/// Install or remove the G6 HE 8K `ModelBouncingKeys=1` override in `/etc/libinput/local-overrides.quirks`
/// via the system's native `pkexec` polkit prompt.
pub fn set_libinput_debounce_disabled(disable: bool) -> Result<LibinputDebounceState, String> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let existing = std::fs::read_to_string(QUIRKS_PATH).unwrap_or_default();
        let cleaned = strip_managed_block(&existing);
        let new_content = if disable {
            if cleaned.is_empty() {
                QUIRK_BLOCK.to_string()
            } else {
                format!("{cleaned}\n{QUIRK_BLOCK}")
            }
        } else {
            cleaned
        };

        let mut child = Command::new("pkexec")
            .args([
                "sh",
                "-c",
                "mkdir -p /etc/libinput && cat > /etc/libinput/local-overrides.quirks && chmod 644 /etc/libinput/local-overrides.quirks",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to launch pkexec: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(new_content.as_bytes())
                .map_err(|e| format!("Failed to write quirks payload: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("Failed waiting for pkexec: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                "Authorization cancelled or failed.".into()
            } else {
                err
            });
        }

        Ok(if disable {
            LibinputDebounceState::DisabledPendingReplug
        } else {
            LibinputDebounceState::Active
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = disable;
        Ok(LibinputDebounceState::NotApplicable)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn quirk_detection_and_strip_roundtrip() {
        assert!(!has_g6he_bouncing_quirk_text(""));
        assert!(has_g6he_bouncing_quirk_text(QUIRK_BLOCK));

        let custom = "[Other Device]\nMatchName=Foo\nAttrResolutionHint=100x100\n";
        let combined = format!("{custom}\n{QUIRK_BLOCK}");
        assert!(has_g6he_bouncing_quirk_text(&combined));
        let stripped = strip_managed_block(&combined);
        assert!(!has_g6he_bouncing_quirk_text(&stripped));
        assert_eq!(stripped, custom);
    }
}
