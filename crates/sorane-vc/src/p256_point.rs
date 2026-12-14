// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! NIST P-256 elliptic-curve point arithmetic for ICAO 9303 PACE (`sorane-identity`).

use p256::elliptic_curve::Group;
use p256::elliptic_curve::ops::Reduce;
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::{AffinePoint, EncodedPoint, ProjectivePoint, Scalar, U256};

fn projective_to_uncompressed(pt: ProjectivePoint) -> Option<[u8; 65]> {
    if bool::from(pt.is_identity()) {
        return None;
    }
    let encoded = pt.to_affine().to_encoded_point(false);
    encoded.as_bytes().try_into().ok()
}

fn decode_uncompressed(bytes: &[u8]) -> Option<ProjectivePoint> {
    if bytes.len() != 65 || bytes[0] != 0x04 {
        return None;
    }
    let ep = EncodedPoint::from_bytes(bytes).ok()?;
    let affine: Option<AffinePoint> = AffinePoint::from_encoded_point(&ep).into();
    affine.map(ProjectivePoint::from)
}

/// Multiplies the NIST P-256 generator `G` by a 32-byte big-endian scalar, returning uncompressed `0x04 || x || y`.
pub fn p256_base_mul_uncompressed(scalar_be: &[u8; 32]) -> Option<[u8; 65]> {
    let k = Scalar::reduce(U256::from_be_slice(scalar_be));
    projective_to_uncompressed(ProjectivePoint::GENERATOR * k)
}

/// Multiplies an uncompressed NIST P-256 point (`0x04 || x || y`) by a 32-byte big-endian scalar.
pub fn p256_point_mul_uncompressed(scalar_be: &[u8; 32], point: &[u8]) -> Option<[u8; 65]> {
    let pt = decode_uncompressed(point)?;
    let k = Scalar::reduce(U256::from_be_slice(scalar_be));
    projective_to_uncompressed(pt * k)
}

/// Adds two uncompressed NIST P-256 points (`0x04 || x || y`).
pub fn p256_point_add_uncompressed(p_bytes: &[u8], q_bytes: &[u8]) -> Option<[u8; 65]> {
    let p = decode_uncompressed(p_bytes)?;
    let q = decode_uncompressed(q_bytes)?;
    projective_to_uncompressed(p + q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_mul_point_mul_add_and_rejections() {
        let mut s2 = [0u8; 32];
        s2[31] = 2;
        let mut s3 = [0u8; 32];
        s3[31] = 3;
        let mut s5 = [0u8; 32];
        s5[31] = 5;
        let mut s6 = [0u8; 32];
        s6[31] = 6;

        let p2 = p256_base_mul_uncompressed(&s2).expect("2*G");
        let p3 = p256_base_mul_uncompressed(&s3).expect("3*G");
        let p5 = p256_base_mul_uncompressed(&s5).expect("5*G");
        let p6 = p256_base_mul_uncompressed(&s6).expect("6*G");

        assert_eq!(p256_point_add_uncompressed(&p2, &p3), Some(p5));
        assert_eq!(p256_point_mul_uncompressed(&s3, &p2), Some(p6));
        assert_eq!(p256_point_mul_uncompressed(&s2, &p3), Some(p6));

        // Zero scalar yields identity -> None
        assert_eq!(p256_base_mul_uncompressed(&[0u8; 32]), None);

        // Off-curve point rejected
        let mut bad = p2;
        bad[64] ^= 0x01;
        assert_eq!(p256_point_mul_uncompressed(&s2, &bad), None);
        assert_eq!(p256_point_add_uncompressed(&bad, &p3), None);
    }
}
