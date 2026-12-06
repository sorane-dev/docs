// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! UI-independent identity document readers and cryptographic verifiers for soraneDocs:
//! - Japanese MyNumber Card (JPKI / APDU / PC/SC & mobile NFC transports)
//! - Japanese Driver's License (JPDL)
//! - ICAO 9303 ePassport (BAC, PACE, Passive Authentication, SOD/CSCA verification)

pub mod csca;
pub mod jpdl_card;
pub mod jpki_card;
pub mod passport_card;
pub mod passport_signature;
