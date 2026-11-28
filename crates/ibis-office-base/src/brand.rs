// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Compile-time product branding constants loaded from the repository-root `brand.json`.

include!(concat!(env!("OUT_DIR"), "/brand_generated.rs"));
