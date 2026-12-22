//! Counts a process's handles by object type, for finding a handle leak
//! without extra tools: `handle_types <pid>` prints one `<count> <type>`
//! line per type, then the total. Run it elevated (the system handle list
//! needs an administrator). Prints counts and type names only.
//!
//! The handles come from NtQuerySystemInformation(SystemExtendedHandle-
//! Information), the type names from NtQueryObject(ObjectTypesInformation),
//! matched by type index. Both are documented in the Windows SDK headers
//! (winternl.h, ntdll's exports) but may change between Windows versions:
//! a diagnostic tool, not product code.

use std::collections::BTreeMap;
use std::ffi::c_void;

const SYSTEM_EXTENDED_HANDLE_INFORMATION: u32 = 64;
const OBJECT_TYPES_INFORMATION: u32 = 3;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, returned: *mut u32) -> i32;
    fn NtQueryObject(handle: *mut c_void, class: u32, info: *mut c_void, len: u32, returned: *mut u32) -> i32;
}

/// SYSTEM_HANDLE_TABLE_ENTRY_INFO_EX
#[repr(C)]
#[derive(Clone, Copy)]
struct HandleEntry {
    object: *mut c_void,
    process_id: usize,
    handle: usize,
    access: u32,
    backtrace: u16,
    type_index: u16,
    attributes: u32,
    reserved: u32,
}

/// UNICODE_STRING
#[repr(C)]
#[derive(Clone, Copy)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// The part of OBJECT_TYPE_INFORMATION read here, and its full size
#[repr(C)]
#[derive(Clone, Copy)]
struct TypeInfoHead {
    name: UnicodeString,
}
const TYPE_INFO_SIZE: usize = 104;
/// Offset of OBJECT_TYPE_INFORMATION::TypeIndex
const TYPE_INDEX_OFFSET: usize = 90;

/// Calls `query` with a growing buffer until it fits
fn query(mut f: impl FnMut(*mut c_void, u32, *mut u32) -> i32) -> Vec<u8> {
    let mut len = 1 << 16;
    loop {
        // u64 elements: the structures inside need 8-byte alignment
        let mut buf = vec![0u64; len / 8];
        let mut returned = 0u32;
        let st = f(buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut returned);
        if st == STATUS_INFO_LENGTH_MISMATCH {
            len = (returned as usize).max(len * 2) + 4096;
            continue;
        }
        assert!(st >= 0, "query failed: NTSTATUS 0x{:08X}", st as u32);
        // SAFETY: buf is len bytes of plain integers
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8) }.to_vec();
        return bytes;
    }
}

/// Type index -> type name
fn type_names() -> BTreeMap<u16, String> {
    // SAFETY: a null handle asks for every type; buffer and length are ours
    let buf = query(|p, l, r| unsafe { NtQueryObject(std::ptr::null_mut(), OBJECT_TYPES_INFORMATION, p, l, r) });
    let count = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
    let mut names = BTreeMap::new();
    let mut at = 8; // aligned after NumberOfTypes
    for i in 0..count {
        if at + TYPE_INFO_SIZE > buf.len() {
            break;
        }
        // SAFETY: at is inside buf, 8-byte aligned; the structure is plain data
        let head: TypeInfoHead = unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
        let index = buf[at + TYPE_INDEX_OFFSET];
        let name_len = head.name.length as usize / 2;
        let name = if head.name.buffer.is_null() {
            String::new()
        } else {
            // SAFETY: the name points into buf (NtQueryObject places it
            // after the structure)
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(head.name.buffer, name_len) })
        };
        // Before Windows 8.1 the index was the position + 2
        names.insert(if index == 0 { (i + 2) as u16 } else { u16::from(index) }, name);
        at += TYPE_INFO_SIZE + head.name.maximum_length as usize;
        at = at.div_ceil(8) * 8;
    }
    names
}

fn main() {
    let pid: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("usage: handle_types <pid>");
    let names = type_names();
    // SAFETY: buffer and length are ours
    let buf = query(|p, l, r| unsafe { NtQuerySystemInformation(SYSTEM_EXTENDED_HANDLE_INFORMATION, p, l, r) });
    let count = usize::from_ne_bytes(buf[0..8].try_into().unwrap());
    let entries = 16; // NumberOfHandles, Reserved
    let mut by_type: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = 0;
    for i in 0..count {
        let at = entries + i * size_of::<HandleEntry>();
        if at + size_of::<HandleEntry>() > buf.len() {
            break;
        }
        // SAFETY: inside buf; plain data
        let e: HandleEntry = unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
        if e.process_id != pid {
            continue;
        }
        total += 1;
        let name = names.get(&e.type_index).cloned().unwrap_or_else(|| format!("type{}", e.type_index));
        *by_type.entry(name).or_default() += 1;
    }
    for (name, n) in &by_type {
        println!("{n} {name}");
    }
    println!("{total} total");
}
