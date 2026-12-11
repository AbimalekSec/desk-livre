//! Facts verified in the original AnyDesk.exe loader (Deep mode, Ghidra).
//!
//! AnyDesk.exe is packed: the real application only exists in memory after the
//! loader expands it into `.itext`. These are the loader mechanics that could
//! be read statically, with the function that proves each one. They are kept
//! here as reference material and checked by `cargo test`; the app itself does
//! not need them. `MECHANICS.md` explains them in full.

#![allow(dead_code)]

/// Multiplier of the loader's byte-decryption generator.
/// From `FUN_004033f4`, `FUN_004037e9` and `FUN_00403835`.
pub const LCG_MUL: u32 = 0x0019_660d;
/// Increment of the same generator.
pub const LCG_ADD: u32 = 0x3c6e_f35f;

/// Seed and length used by `FUN_004033f4` on the loader data block at `0x219a000`.
/// The loop in the disassembly runs 0x81b4cc times: it decrypts the whole
/// `.data` section, not just the first 0x1124 bytes.
pub const LDR_DATA_SEED: u32 = 0x1124;
pub const LDR_DATA_LEN: usize = 0x81b4cc;

/// LZMA properties of the packed payload, read from the first five decrypted
/// bytes at `0x219a000`: props 0x5d means lc=3, lp=0, pb=2; dictionary 64 MiB.
pub const LZMA_PROPS: u8 = 0x5d;
pub const LZMA_DICT_SIZE: u32 = 0x0400_0000;

/// The unpacked payload is a PE32 image with this base, entry point and size
/// (its raw section data ends at 0x1d75000; SizeOfImage is 0x1d81000).
pub const INNER_IMAGE_BASE: u32 = 0x1000_0000;
pub const INNER_ENTRY: u32 = 0x1061_24ef;
pub const INNER_FILE_SIZE: usize = 0x1d75000;

/// Seed used by `FUN_004037e9(0x3567ed37, 0x2199000, 0xe)`.
pub const THUNK_SEED: u32 = 0x3567_ed37;
/// Seed used for the 25 bytes at `0x2199010`.
pub const ENTRY_THUNK_SEED: u32 = 0x5bd7_1594;

/// One byte of the loader's decryption: `state = state*a + c`, then XOR with
/// the top byte of the state (`state >> 12`).
pub fn ldr_xor(seed: u32, data: &[u8]) -> Vec<u8> {
    let mut state = seed;
    data.iter()
        .map(|b| {
            state = state.wrapping_mul(LCG_MUL).wrapping_add(LCG_ADD);
            ((state >> 12) as u8) ^ b
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn decrypts_loader_thunk_names() {
        // 14 bytes at 0x2199000, decrypted by FUN_004037e9.
        assert_eq!(
            ldr_xor(THUNK_SEED, &unhex("e25ca07a3096b1b1fd34e0ea3a56")),
            b"ldr_thunk_data"
        );
        // 25 bytes at 0x2199010, decrypted by FUN_004037e9.
        assert_eq!(
            ldr_xor(
                ENTRY_THUNK_SEED,
                &unhex("ec86e5f5604c5b17a37b74ae1c35d965360c2f01c54af78578")
            ),
            b"loader_entry_thread_thunk"
        );
    }

    #[test]
    fn adaptive_quality_needs_both_switches() {
        // FUN_1096e440 returns the AND of the image and session switches.
        assert!(!crate::mechanics::adaptive_quality_enabled(false, false));
        assert!(!crate::mechanics::adaptive_quality_enabled(true, false));
        assert!(!crate::mechanics::adaptive_quality_enabled(false, true));
        assert!(crate::mechanics::adaptive_quality_enabled(true, true));
    }

    #[test]
    fn quality_descriptor_subsampling() {
        // FUN_109da850: descriptor 0 prints 420, descriptor 1 prints 444.
        assert_eq!(crate::mechanics::quality_subsampling(0), "4:2:0");
        assert_eq!(crate::mechanics::quality_subsampling(1), "4:4:4");
        assert_eq!(crate::mechanics::quality_subsampling(2), "4:4:4");
    }

    #[test]
    fn mechanics_sheet_matches_code() {
        let sheet: serde_json::Value =
            serde_json::from_str(include_str!("../mechanics.json")).unwrap();
        let value = |name: &str| -> serde_json::Value {
            sheet["values"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == name)
                .unwrap_or_else(|| panic!("missing mechanics value: {name}"))["value"]
                .clone()
        };

        assert_eq!(value("session time limit"), "none");
        assert_eq!(
            value("concurrent sessions"),
            crate::mechanics::CONCURRENT_SESSIONS as u64
        );
        assert_eq!(value("default port"), crate::mechanics::DEFAULT_PORT as u64);
        assert_eq!(
            value("discovery port"),
            crate::mechanics::DISCOVERY_PORT as u64
        );
        assert_eq!(
            value("discovery multicast ip"),
            "239.255.102.18"
        );
        assert_eq!(
            value("discovery repeat interval ms"),
            crate::mechanics::DISCOVERY_REPEAT_INTERVAL_MS
        );
        assert_eq!(
            value("discovery repeat limit"),
            crate::mechanics::DISCOVERY_REPEAT_LIMIT as u64
        );
        assert_eq!(
            value("discovery buffer interval ms"),
            crate::mechanics::DISCOVERY_BUFFER_INTERVAL_MS
        );
        assert_eq!(
            value("discovery port range"),
            crate::mechanics::DISCOVERY_PORT_RANGE as u64
        );
        assert_eq!(
            value("desk address digits"),
            crate::mechanics::DESK_ADDRESS_DIGITS as u64
        );
        assert_eq!(value("capture fps"), crate::mechanics::CAPTURE_FPS as u64);
        assert_eq!(
            value("frame interval ms"),
            crate::mechanics::FRAME_INTERVAL_MS
        );
        assert_eq!(
            value("quality preset default"),
            crate::mechanics::QUALITY_PRESET_DEFAULT as u64
        );
        assert_eq!(
            value("quality adaptive default"),
            crate::mechanics::QUALITY_ADAPTIVE_DEFAULT
        );
        assert_eq!(
            value("jpeg subsampling low"),
            crate::mechanics::QUALITY_SUBSAMPLING[0]
        );
        assert_eq!(
            value("jpeg subsampling medium and high"),
            crate::mechanics::QUALITY_SUBSAMPLING[1]
        );
        assert_eq!(
            value("adaptive quality needs session switch"),
            crate::mechanics::adaptive_quality_enabled(true, true)
        );
        assert_eq!(
            value("adaptive quality downshift bytes"),
            crate::mechanics::ADAPTIVE_DOWNSHIFT_BYTES as u64
        );
        assert_eq!(
            value("adaptive quality upshift bytes"),
            crate::mechanics::ADAPTIVE_UPSHIFT_BYTES as u64
        );
        assert_eq!(
            value("auth salt bytes"),
            crate::mechanics::AUTH_SALT_BYTES as u64
        );
        assert_eq!(
            value("jpeg quality high"),
            crate::mechanics::JPEG_QUALITY[2] as u64
        );
        assert_eq!(
            value("max frame width high"),
            crate::mechanics::MAX_FRAME_WIDTH[2] as u64
        );
        assert_eq!(
            value("file chunk bytes"),
            crate::mechanics::FILE_CHUNK as u64
        );
        assert_eq!(
            value("incoming accept timeout seconds"),
            crate::mechanics::INCOMING_ACCEPT_TIMEOUT_SECS
        );
        assert_eq!(
            value("clipboard sync default"),
            crate::mechanics::CLIPBOARD_SYNC_DEFAULT
        );
        assert_eq!(
            value("idle auto-disconnect seconds (original, not adopted)"),
            crate::mechanics::ORIGINAL_IDLE_DISCONNECT_SECS
        );
        assert_eq!(
            value("session recording format"),
            crate::mechanics::RECORDING_FORMAT
        );
        assert_eq!(
            value("recordings folder"),
            crate::mechanics::RECORDING_DIR
        );
        assert_eq!(value("password auth"), "sha256 challenge-response");
        assert_eq!(
            value("address book items per page"),
            crate::mechanics::BOOK_ITEMS_PER_PAGE as u64
        );
        assert_eq!(
            value("keep accept after close"),
            crate::mechanics::KEEP_ACCEPT_AFTER_CLOSE
        );
        assert_eq!(
            value("chat enabled default"),
            crate::mechanics::CHAT_ENABLED_DEFAULT
        );
        assert_eq!(
            value("file manager enabled default"),
            crate::mechanics::FILE_MANAGER_ENABLED_DEFAULT
        );
        assert_eq!(
            value("screen recording enabled default"),
            crate::mechanics::SCREEN_RECORDING_ENABLED_DEFAULT
        );
        assert_eq!(
            value("monitor switch timeout ms"),
            crate::mechanics::MONITOR_SWITCH_TIMEOUT_MS
        );
    }
}
