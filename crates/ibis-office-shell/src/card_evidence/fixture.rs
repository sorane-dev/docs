// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use crate::jpki_card::CardTransport;

pub(crate) const NUMBER: &str = "000000000000";

#[derive(Default)]
pub(crate) struct MyNumberFixture {
    pub(super) pin_verified: bool,
    pub(super) number_reads: usize,
    pub(super) surface_pin_reference: u8,
    surface_verified: bool,
}

impl CardTransport for MyNumberFixture {
    fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
        let mut result = match apdu {
            [0, 0xa4, 4, 0x0c, 10, aid @ ..] if aid == crate::jpki_card::AID_CARD_AP => vec![],
            [0, 0xa4, 4, 0x0c, 10, aid @ ..] if aid == crate::jpki_card::AID_SURFACE_AP => {
                vec![]
            }
            [0, 0xa4, 2, 0x0c, 2, 0, 0x11] => vec![],
            [0, 0xa4, 2, 0x0c, 2, 0, reference @ (0x12 | 0x13)] => {
                self.surface_pin_reference = *reference;
                vec![]
            }
            [0, 0x20, 0, 0x80, 14, code @ ..]
                if self.surface_pin_reference == 0x12 && code == b"90010120350001" =>
            {
                self.surface_verified = true;
                vec![]
            }
            [0, 0x20, 0, 0x80, 12, code @ ..]
                if self.surface_pin_reference == 0x13 && code == NUMBER.as_bytes() =>
            {
                self.surface_verified = true;
                vec![]
            }
            [0, 0xa4, 2, 0x0c, 2, 0, 2] if self.surface_verified => vec![],
            [0, 0xb0, 0, 0, 16] if self.surface_verified => {
                vec![
                    0xff, 0x20, 11, 0xdf, 0x27, 4, 0xff, 0xd8, 0xff, 0xd9, 0xdf, 0x2a, 1, b'Z',
                ]
            }
            [0, 0x20, 0, 0x80, 4, b'1', b'2', b'3', b'4'] => {
                self.pin_verified = true;
                vec![]
            }
            [0, 0xb0, 0x81, 0, 0] if self.pin_verified => {
                self.number_reads += 1;
                [
                    vec![0xff, 0x10, 15, 0xdf, 0x11, 12],
                    NUMBER.as_bytes().to_vec(),
                ]
                .concat()
            }
            [0, 0xb0, 0x82, 0, 0] if self.pin_verified => {
                let mut fields = Vec::new();
                for (tag, value) in [
                    (0x22, "試験 太郎"),
                    (0x23, "架空住所"),
                    (0x24, "19900101"),
                    (0x25, "1"),
                ] {
                    fields.extend([0xdf, tag, value.len() as u8]);
                    fields.extend_from_slice(value.as_bytes());
                }
                [vec![0xff, 0x20, fields.len() as u8], fields].concat()
            }
            _ => return Err("Unexpected command in synthetic My Number APDU transcript".into()),
        };
        result.extend([0x90, 0]);
        Ok(result)
    }
}
