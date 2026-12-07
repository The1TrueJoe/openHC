//! CEFDK MFH (Master Flash Header) item-table editing — the piece that makes a
//! *no-serial* openHC install safe.
//!
//! The MFH item table lives at [`TABLE_OFF`] in SPI-NOR (`mtd0`). The CEFDK mask
//! ROM validates it with a plain **SHA-256** over the bytes preceding the hash,
//! so any edit MUST recompute that hash or the box hangs before serial (a real
//! brick, since the recovery button does not restore `mtd0`). This module
//! reproduces exactly what CEFDK's own `mfh add script` does, verified
//! byte-for-byte against a live controller.
//!
//! Layout (all offsets relative to [`TABLE_OFF`]):
//!   0x000  header: [ver=1, 0, next_ptr, count, ver2=1, 0,0,0]  (8×u32)
//!   0x020  items, [`ITEM_LEN`] bytes each:
//!            [flags(u32), offset(u32), size(u32), 0,0,0, type(u32), 0]
//!   0x1e0  32-byte SHA-256 of [0x000 .. 0x1e0]
//!
//! The quirk that bit us: the LAST populated item's `type` field always reads 0
//! (a terminator); an item's real type is only written once a later item
//! supersedes it. So appending an item means writing the *previous* last item's
//! real type as well.

use sha2::{Digest, Sha256};

/// SPI-NOR byte offset of the MFH item table.
pub const TABLE_OFF: usize = 0x80000;
/// Header size, then 32-byte items.
pub const HDR_LEN: usize = 0x20;
pub const ITEM_LEN: usize = 0x20;
/// Offset (within the table) of the count field, and of the SHA-256.
pub const COUNT_OFF: usize = 0x0c;
pub const HASH_OFF: usize = 0x1e0;
/// `flags` marking an item valid.
pub const FLAG_VALID: u32 = 0x8000_0000;
/// The type value CEFDK stores for a `script` item (also what any last item
/// reads, being the terminator).
pub const TYPE_SCRIPT: u32 = 0;
/// The real type of the `kernel` item — the last item on the EA family, whose
/// real type must be written when a script is appended after it.
pub const TYPE_KERNEL: u32 = 0x15;

/// Where CEFDK places new user-managed item content on the EA family: just past
/// `ip_params` (0x91010), rounded up to a 0x200 boundary.
pub const EA_CONTENT_OFF: u32 = 0x91200;

fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn wr32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// Is there a valid item at `off` of exactly `len` bytes in the table `tbl`?
pub fn has_item(tbl: &[u8], off: u32, len: u32) -> bool {
    if tbl.len() < HASH_OFF {
        return false;
    }
    let count = (rd32(tbl, COUNT_OFF) as usize).min((HASH_OFF - HDR_LEN) / ITEM_LEN);
    (0..count).map(|i| HDR_LEN + i * ITEM_LEN).any(|o| {
        rd32(tbl, o) == FLAG_VALID && rd32(tbl, o + 4) == off && rd32(tbl, o + 8) == len
    })
}

/// Does the stock table already hold the EA3's own script item (0x91000, 0x800
/// bytes)? CEFDK runs that one, so openHC's script goes into it, not a new item.
pub fn has_stock_script_slot(tbl: &[u8]) -> bool {
    has_item(tbl, STOCK_SCRIPT_OFF, STOCK_SCRIPT_LEN)
}

/// The EA3's stock script item (`mfh list`: script 0x91000 0x800).
pub const STOCK_SCRIPT_OFF: u32 = 0x91000;
pub const STOCK_SCRIPT_LEN: u32 = 0x800;

/// Append a `script` item to the MFH table region `tbl` (exactly the 0x200 bytes
/// starting at [`TABLE_OFF`]), pointing at `content_off`/`content_len`, and
/// recompute the SHA-256. `prev_last_type` is the real type of the item that is
/// currently last ([`TYPE_KERNEL`] on the EA family). Returns the item index
/// used, or an error if the table is full or already has a script.
///
/// This mirrors CEFDK `mfh add script` byte-for-byte (see the module docs).
pub fn append_script(
    tbl: &mut [u8],
    content_off: u32,
    content_len: u32,
    prev_last_type: u32,
) -> Result<usize, String> {
    if tbl.len() < 0x200 {
        return Err("table region must be at least 0x200 bytes".into());
    }
    let count = rd32(tbl, COUNT_OFF) as usize;
    if count == 0 {
        return Err("empty MFH table".into());
    }
    // New item goes at slot `count`; its entry must stay before the hash.
    let new_item = HDR_LEN + count * ITEM_LEN;
    if new_item + ITEM_LEN > HASH_OFF {
        return Err("MFH table full — no room for another item before the hash".into());
    }
    // The current last item (slot count-1) reads type 0; write its real type.
    let last = HDR_LEN + (count - 1) * ITEM_LEN;
    wr32(tbl, last + 0x18, prev_last_type);
    // Write the new script entry (its type field stays 0 as the new terminator).
    for b in &mut tbl[new_item..new_item + ITEM_LEN] {
        *b = 0;
    }
    wr32(tbl, new_item + 0x00, FLAG_VALID);
    wr32(tbl, new_item + 0x04, content_off);
    wr32(tbl, new_item + 0x08, content_len);
    wr32(tbl, new_item + 0x18, TYPE_SCRIPT);
    // Bump the count and recompute the integrity hash.
    wr32(tbl, COUNT_OFF, (count + 1) as u32);
    rehash(tbl);
    Ok(count)
}

/// Remove the trailing `script` item this module's [`append_script`] added,
/// returning the table to stock: zero the script entry (the last item), clear the
/// now-last item's real type back to the terminator 0, decrement the count and
/// recompute the SHA-256. The exact inverse of `append_script`, so
/// `remove_script(append_script(clean)) == clean` byte-for-byte — which is what
/// makes a software return-to-stock safe: CEFDK then boots the stock kernel item
/// again, exactly as it did before openHC was installed.
///
/// Refuses unless the last item actually looks like our script (valid flag, type
/// 0 terminator, pointing into the EA user-content region) so it can never strip
/// a legitimate stock item. Returns the new count.
pub fn remove_script(tbl: &mut [u8]) -> Result<usize, String> {
    if tbl.len() < 0x200 {
        return Err("table region must be at least 0x200 bytes".into());
    }
    let count = rd32(tbl, COUNT_OFF) as usize;
    if count < 2 {
        return Err("MFH table has no appended item to remove".into());
    }
    if openhc_script_index(tbl) != Some(count - 1) {
        return Err("last MFH item is not an openHC script entry — refusing".into());
    }
    let script = HDR_LEN + (count - 1) * ITEM_LEN;
    for b in &mut tbl[script..script + ITEM_LEN] {
        *b = 0;
    }
    // The item that is now last becomes the terminator: its type reads 0 again.
    let last = HDR_LEN + (count - 2) * ITEM_LEN;
    wr32(tbl, last + 0x18, 0);
    wr32(tbl, COUNT_OFF, (count - 1) as u32);
    rehash(tbl);
    Ok(count - 1)
}

/// Where [`append_script`] may point openHC's script: the EA user-content window,
/// and small. [`remove_script`] only strips an item that matches this.
fn is_openhc_content(off: u32, len: u32) -> bool {
    (0x9_0000..0xa_0000).contains(&off) && len < 0x1000
}

/// Index of openHC's script item: the LAST item, valid, type 0, pointing into the
/// EA user-content window. The stock kernel item also reads type 0 as the
/// terminator, but it lives far outside that window and is megabytes long.
fn openhc_script_index(tbl: &[u8]) -> Option<usize> {
    if tbl.len() < 0x200 {
        return None;
    }
    let count = rd32(tbl, COUNT_OFF) as usize;
    if count < 2 || HDR_LEN + count * ITEM_LEN > HASH_OFF {
        return None;
    }
    let o = HDR_LEN + (count - 1) * ITEM_LEN;
    (rd32(tbl, o) == FLAG_VALID
        && rd32(tbl, o + 0x18) == TYPE_SCRIPT
        && is_openhc_content(rd32(tbl, o + 4), rd32(tbl, o + 8)))
    .then_some(count - 1)
}

/// Point openHC's script item at `content_off`/`content_len`. A box that already
/// has it (an earlier openHC install) gets that item rewritten in place; any other
/// box gets one appended. Never two openHC items, so [`remove_script`] still
/// returns the table to stock. Returns the item index.
pub fn set_script(
    tbl: &mut [u8],
    content_off: u32,
    content_len: u32,
    prev_last_type: u32,
) -> Result<usize, String> {
    if tbl.len() < 0x200 {
        return Err("table region must be at least 0x200 bytes".into());
    }
    if !is_openhc_content(content_off, content_len) {
        return Err(format!(
            "script {content_len:#x} B at {content_off:#x} is outside the EA user-content window"
        ));
    }
    let Some(i) = openhc_script_index(tbl) else {
        return append_script(tbl, content_off, content_len, prev_last_type);
    };
    let o = HDR_LEN + i * ITEM_LEN;
    wr32(tbl, o + 4, content_off);
    wr32(tbl, o + 8, content_len);
    rehash(tbl);
    Ok(i)
}

fn rehash(tbl: &mut [u8]) {
    let digest = Sha256::digest(&tbl[0..HASH_OFF]);
    tbl[HASH_OFF..HASH_OFF + 32].copy_from_slice(&digest);
}

#[cfg(test)]
mod tests {
    use super::*;

    // The clean 12-item MFH table read from a live EA1 (hash 91aaef98...).
    const CLEAN_TABLE: &str = "0100000000000000000208000c0000000100000000000000000000000000000000000080000000000000010000000000000000000000000001000000000000000000008000f00700000800000000000000000000000000000900000000000000000000800008090008070000000000000000000000000000ffffffff00000000000000800000e000000000000000000000000000000000000200000000000000000000800000010000f0060000000000000000000000000003000000000000000000008000f807000008000000000000000000000000000010000000000000000000008000080800000001000000000000000000000000001200000000000000000000800010090010000000000000000000000000000000040000000000000000000080080f0a00f0050000000000000000000000000000080000000000000000000080f8140a0038d20f0000000000000000000000000005000000000000000000008000e819000000010000000000000000000000000007000000000000000000008000e81a00c0f36a0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000098efaa915dcf35e78d8c3085e2e96c5321c3e7fdcca53d324b7d43994d123e51";

    // ea3v2's stock table (13 items, script item 7 at 0x91000/0x800), read 2026-12-07.
    const EA3_TABLE: &str = "0100000000000000000208000d0000000100000000000000000000000000000000000080000000000000010000000000000000000000000001000000000000000000008000f00700000800000000000000000000000000000900000000000000000000800008090008070000000000000000000000000000ffffffff00000000000000800000e000000000000000000000000000000000000200000000000000000000800000010000f0060000000000000000000000000003000000000000000000008000f8070000080000000000000000000000000000100000000000000000000080000808000000010000000000000000000000000015000000000000000000008000100900000800000000000000000000000000001200000000000000000000800018090010000000000000000000000000000000040000000000000000000080080f0a00f0050000000000000000000000000000080000000000000000000080f8140a0038d20f0000000000000000000000000005000000000000000000008000e819000000010000000000000000000000000007000000000000000000008000e81a004056680000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000a6090e3258f8b46ea2d96b94692c01a985357e3002149bfdd9a22a0289c737aa";

    fn unhex(h: &str) -> Vec<u8> {
        (0..h.len() / 2).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap()).collect()
    }

    #[test]
    fn ea3_table_has_its_own_script_slot() {
        let t = unhex(EA3_TABLE);
        assert_eq!(&Sha256::digest(&t[0..HASH_OFF])[..], &t[HASH_OFF..HASH_OFF + 32]);
        assert!(has_stock_script_slot(&t));
        assert!(!has_stock_script_slot(&clean()), "the EA1 has no stock script item");
    }

    fn clean() -> Vec<u8> {
        (0..CLEAN_TABLE.len() / 2)
            .map(|i| u8::from_str_radix(&CLEAN_TABLE[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn clean_table_hash_is_sha256_of_the_head() {
        let t = clean();
        assert_eq!(&Sha256::digest(&t[0..HASH_OFF])[..], &t[HASH_OFF..HASH_OFF + 32]);
    }

    #[test]
    fn append_script_reproduces_cefdk_mfh_add_exactly() {
        // CEFDK `mfh add script 0 <src> 0x100` on this unit produced a table
        // whose SHA-256 is this (captured live). Reproduce it.
        let mut t = clean();
        let idx = append_script(&mut t, EA_CONTENT_OFF, 0x100, TYPE_KERNEL).unwrap();
        assert_eq!(idx, 12, "script appended as the 13th item");
        assert_eq!(rd32(&t, COUNT_OFF), 13);
        let expected = "b817c784c83f718da0d536f452769cc607d1c79e35085f2b3792b06779062c07";
        let got: String = t[HASH_OFF..HASH_OFF + 32].iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got, expected, "table hash must match CEFDK's own output");
        // The previous last item (kernel) now carries its real type.
        assert_eq!(rd32(&t, HDR_LEN + 11 * ITEM_LEN + 0x18), TYPE_KERNEL);
        // The new script entry.
        assert_eq!(rd32(&t, HDR_LEN + 12 * ITEM_LEN + 0x00), FLAG_VALID);
        assert_eq!(rd32(&t, HDR_LEN + 12 * ITEM_LEN + 0x04), EA_CONTENT_OFF);
        assert_eq!(rd32(&t, HDR_LEN + 12 * ITEM_LEN + 0x08), 0x100);
    }

    #[test]
    fn hash_stays_self_consistent_for_any_size() {
        let mut t = clean();
        append_script(&mut t, EA_CONTENT_OFF, 241, TYPE_KERNEL).unwrap();
        assert_eq!(&Sha256::digest(&t[0..HASH_OFF])[..], &t[HASH_OFF..HASH_OFF + 32]);
    }

    #[test]
    fn remove_script_is_the_exact_inverse_of_append() {
        // append then remove must reproduce the clean table byte-for-byte,
        // including the integrity hash — the guarantee return-to-stock relies on.
        let orig = clean();
        let mut t = orig.clone();
        append_script(&mut t, EA_CONTENT_OFF, 0x100, TYPE_KERNEL).unwrap();
        assert_ne!(t, orig, "append must change the table");
        let n = remove_script(&mut t).unwrap();
        assert_eq!(n, 12);
        assert_eq!(t, orig, "remove_script must restore the clean table exactly");
    }

    // The 13-item MFH table of the EA-3 v2 (00:0f:ff:94:ee:02), read 2026-10-15:
    // CEFDK's `script on` inserted item [7] (0x91000, 0x800, type 0x12) and moved
    // ip_params to 0x91800.
    const EA3_SCRIPT_ON_TABLE: &str = "0100000000000000000208000d0000000100000000000000000000000000000000000080000000000000010000000000000000000000000001000000000000000000008000f00700000800000000000000000000000000000900000000000000000000800008090008070000000000000000000000000000ffffffff00000000000000800000e000000000000000000000000000000000000200000000000000000000800000010000f0060000000000000000000000000003000000000000000000008000f8070000080000000000000000000000000000100000000000000000000080000808000000010000000000000000000000000015000000000000000000008000100900000800000000000000000000000000001200000000000000000000800018090010000000000000000000000000000000040000000000000000000080080f0a00f0050000000000000000000000000000080000000000000000000080f8140a0038d20f0000000000000000000000000005000000000000000000008000e819000000010000000000000000000000000007000000000000000000008000e81a004056680000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000a6090e3258f8b46ea2d96b94692c01a985357e3002149bfdd9a22a0289c737aa";

    #[test]
    fn has_item_tells_a_script_on_box_from_a_virgin_one() {
        let ea3: Vec<u8> = (0..EA3_SCRIPT_ON_TABLE.len() / 2)
            .map(|i| u8::from_str_radix(&EA3_SCRIPT_ON_TABLE[i * 2..i * 2 + 2], 16).unwrap())
            .collect();
        assert_eq!(&Sha256::digest(&ea3[0..HASH_OFF])[..], &ea3[HASH_OFF..HASH_OFF + 32]);
        assert!(has_item(&ea3, 0x91000, 0x800), "the EA-3 has the script slot");
        // The virgin EA1 has only ip_params at 0x91000, so it gets the appended item.
        let ea1 = clean();
        assert!(has_item(&ea1, 0x91000, 0x10));
        assert!(!has_item(&ea1, 0x91000, 0x800));
    }

    #[test]
    fn remove_script_refuses_a_clean_table() {
        // A table with no appended script (last item is the stock kernel) must be
        // left untouched — never strip a legitimate stock item.
        let mut t = clean();
        assert!(remove_script(&mut t).is_err());
    }

    #[test]
    fn set_script_on_a_stock_table_is_append() {
        let mut a = clean();
        let mut b = clean();
        append_script(&mut a, EA_CONTENT_OFF, 0xfa, TYPE_KERNEL).unwrap();
        assert_eq!(set_script(&mut b, EA_CONTENT_OFF, 0xfa, TYPE_KERNEL).unwrap(), 12);
        assert_eq!(a, b);
    }

    #[test]
    fn reinstall_rewrites_the_openhc_item_in_place() {
        let mut t = clean();
        set_script(&mut t, EA_CONTENT_OFF, 0xfa, TYPE_KERNEL).unwrap();
        // Install again with a longer script: same item, new size, no second item.
        assert_eq!(set_script(&mut t, EA_CONTENT_OFF, 0x104, TYPE_KERNEL).unwrap(), 12);
        assert_eq!(rd32(&t, COUNT_OFF), 13);
        assert_eq!(rd32(&t, HDR_LEN + 12 * ITEM_LEN + 0x08), 0x104);
        assert_eq!(&Sha256::digest(&t[0..HASH_OFF])[..], &t[HASH_OFF..HASH_OFF + 32]);
        remove_script(&mut t).unwrap();
        assert_eq!(t, clean(), "return-to-stock still gives the clean table back");
    }

    #[test]
    fn reinstall_works_when_the_table_is_full() {
        // The EA1 of 2026-11-15: 13 stock items + openHC's at index 13, so there
        // is no room for a 15th and append_script fails.
        let mut stock13 = clean();
        append_script(&mut stock13, 0x0040_0000, 0x0050_0000, TYPE_KERNEL).unwrap();
        let mut t = stock13.clone();
        assert_eq!(set_script(&mut t, EA_CONTENT_OFF, 0xfa, 0x15).unwrap(), 13);
        assert!(append_script(&mut t.clone(), EA_CONTENT_OFF, 0xfa, 0x15).is_err());
        assert_eq!(set_script(&mut t, EA_CONTENT_OFF, 0x110, 0x15).unwrap(), 13);
        assert_eq!(rd32(&t, COUNT_OFF), 14);
        remove_script(&mut t).unwrap();
        assert_eq!(t, stock13);
    }

    #[test]
    fn set_script_refuses_what_remove_script_could_not_find() {
        let mut t = clean();
        assert!(set_script(&mut t, EA_CONTENT_OFF, 0x1000, TYPE_KERNEL).is_err());
        assert!(set_script(&mut t, 0x80_0000, 0x100, TYPE_KERNEL).is_err());
        assert_eq!(t, clean());
    }
}
