// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#![allow(non_snake_case, non_upper_case_globals)]

use std::ffi::{c_char, c_long, c_ulong, c_void};
use std::sync::OnceLock;

pub type SCardContext = c_long;
pub type SCardHandle = c_long;
pub type DWord = c_ulong;
pub type Long = c_long;
pub const SCARD_SCOPE_SYSTEM: DWord = 2;
pub const SCARD_SHARE_EXCLUSIVE: DWord = 1;
pub const SCARD_PROTOCOL_T0: DWord = 1;
pub const SCARD_PROTOCOL_T1: DWord = 2;
pub const SCARD_RESET_CARD: DWord = 1;

#[repr(C)]
pub struct SCardIoRequest {
    protocol: DWord,
    pci_length: DWord,
}

pub static g_rgSCardT0Pci: SCardIoRequest = SCardIoRequest {
    protocol: SCARD_PROTOCOL_T0,
    pci_length: std::mem::size_of::<SCardIoRequest>() as DWord,
};
pub static g_rgSCardT1Pci: SCardIoRequest = SCardIoRequest {
    protocol: SCARD_PROTOCOL_T1,
    pci_length: std::mem::size_of::<SCardIoRequest>() as DWord,
};

fn library() -> Option<&'static libloading::Library> {
    static LIBRARY: OnceLock<Option<libloading::Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| unsafe { libloading::Library::new("libpcsclite.so.1").ok() })
        .as_ref()
}

macro_rules! pcsc {
    ($(fn $name:ident($($arg:ident: $ty:ty),*);)*) => {$(
        pub unsafe fn $name($($arg: $ty),*) -> Long {
            type Routine = unsafe extern "C" fn($($ty),*) -> Long;
            static ROUTINE: OnceLock<Option<Routine>> = OnceLock::new();
            let routine = ROUTINE.get_or_init(|| {
                let library = library()?;
                let symbol = unsafe { library.get::<Routine>(concat!(stringify!($name), "\0").as_bytes()).ok()? };
                Some(*symbol)
            });
            match routine {
                Some(routine) => unsafe { routine($($arg),*) },
                None => 0x8010_001D_u32 as Long, // SCARD_E_NO_SERVICE
            }
        }
    )*};
}

pcsc! {
    fn SCardEstablishContext(scope: DWord, reserved1: *const c_void, reserved2: *const c_void, context: *mut SCardContext);
    fn SCardReleaseContext(context: SCardContext);
    fn SCardListReaders(context: SCardContext, groups: *const c_char, readers: *mut c_char, length: *mut DWord);
    fn SCardConnect(context: SCardContext, reader: *const c_char, share_mode: DWord, protocols: DWord, card: *mut SCardHandle, protocol: *mut DWord);
    fn SCardDisconnect(card: SCardHandle, disposition: DWord);
    fn SCardTransmit(card: SCardHandle, send_pci: *const SCardIoRequest, send_buf: *const u8, send_len: DWord, receive_pci: *mut SCardIoRequest, receive_buf: *mut u8, receive_len: *mut DWord);
}
