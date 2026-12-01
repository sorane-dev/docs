// SPDX-License-Identifier: MIT
// Copyright (c) madowi contributors
// Adapted from madowi-core/src/card/passport/bp512.rs at b8317339e2552bbcd56e664b4557b2b1d49a883b.
//! brainpoolP512r1 elliptic curve (RFC 5639 §3.6).
//!
//! Minimal implementation for PACE-ECDH-GM (ICAO 9303-11, parameterId=0x0F).
//! Ported from ~/repo/civ.

use crypto_bigint::{
    const_monty_params,
    modular::{ConstMontyForm, ConstMontyParams},
    Choice, CtSelect, U512,
};

const_monty_params!(
    BpP,
    U512,
    "aadd9db8dbe9c48b3fd4e6ae33c9fc07cb308db3b3c9d20ed6639cca703308717d4d9b009bc66842aecda12ae6a380e62881ff2f2d82c68528aa6056583a48f3"
);

pub type Fe = ConstMontyForm<BpP, { BpP::LIMBS }>;

const A_HEX: &str = "7830a3318b603b89e2327145ac234cc594cbdd8d3df91610a83441caea9863bc2ded5d5aa8253aa10a2ef1c98b9ac8b57f1117a72bf2c7b9e7c1ac4d77fc94ca";
// RFC 5639 §3.7 brainpoolP512r1 curve coefficient B. Needed to verify that a
// chip-supplied point actually lies on the curve (#156).
const B_HEX: &str = "3df91610a83441caea9863bc2ded5d5aa8253aa10a2ef1c98b9ac8b57f1117a72bf2c7b9e7c1ac4d77fc94cadc083e67984050b75ebae5dd2809bd638016f723";
const GX_HEX: &str = "81aee4bdd82ed9645a21322e9c4c6a9385ed9f70b5d916c1b43b62eef4d0098eff3b1f78e2d0d48d50d1687b93b97d5f7c6d5047406a5e688b352209bcb9f822";
const GY_HEX: &str = "7dde385d566332ecc0eabfa9cf7822fdf209f70024a57b1aa000c55b881f8111b2dcde494a5f485e5bca4bd88a2763aed1ca2b2fa8f0540678cd1e0f3ad80892";

// RFC 5639 §3.7 brainpoolP512r1 group order n (prime; cofactor 1).
const N_HEX: &str = "aadd9db8dbe9c48b3fd4e6ae33c9fc07cb308db3b3c9d20ed6639cca70330870553e5c414ca92619418661197fac10471db1d381085ddaddb58796829ca90069";

/// True iff `s` (big-endian) is a valid PACE private scalar: `0 < s < n`.
/// Used to reject the biased/zero-permitting scalars flagged in #162.
pub(super) fn scalar_in_range(s: &[u8; 64]) -> bool {
    let v = U512::from_be_slice(s);
    let n = U512::from_be_hex(N_HEX);
    v != U512::ZERO && v < n
}

fn fe(hex: &str) -> Fe {
    Fe::new(&U512::from_be_hex(hex))
}

pub fn curve_a() -> Fe {
    fe(A_HEX)
}

pub fn curve_b() -> Fe {
    fe(B_HEX)
}

pub fn generator() -> AffinePoint {
    AffinePoint {
        x: fe(GX_HEX),
        y: fe(GY_HEX),
    }
}

// ── Field helpers ─────────────────────────────────────────────────────────────

#[inline]
fn fe_add(a: Fe, b: Fe) -> Fe {
    a + b
}
#[inline]
fn fe_sub(a: Fe, b: Fe) -> Fe {
    a - b
}
#[inline]
fn fe_mul(a: Fe, b: Fe) -> Fe {
    a * b
}
#[inline]
fn fe_double(a: Fe) -> Fe {
    fe_add(a, a)
}
#[inline]
fn fe_triple(a: Fe) -> Fe {
    fe_add(fe_double(a), a)
}
// Only the vartime reference scalar-mul (test oracle) needs ·8; the shipped
// RCB path does not.
#[cfg(test)]
#[inline]
fn fe_octuple(a: Fe) -> Fe {
    fe_double(fe_double(fe_double(a)))
}

pub(super) fn fe_inv(a: Fe) -> Fe {
    let p = BpP::PARAMS.modulus().get();
    let exp = p.wrapping_sub(&U512::from_u8(2));
    a.pow(&exp)
}

// ── Affine point ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct AffinePoint {
    pub x: Fe,
    pub y: Fe,
}

impl AffinePoint {
    pub fn identity() -> Self {
        Self {
            x: Fe::ZERO,
            y: Fe::ZERO,
        }
    }

    pub fn is_identity(&self) -> bool {
        let x: [u8; 64] = self.x.retrieve().to_be_bytes().into();
        let y: [u8; 64] = self.y.retrieve().to_be_bytes().into();
        x.iter().all(|b| *b == 0) && y.iter().all(|b| *b == 0)
    }

    pub fn to_uncompressed(&self) -> [u8; 129] {
        let mut out = [0u8; 129];
        out[0] = 0x04;
        let x: [u8; 64] = self.x.retrieve().to_be_bytes().into();
        let y: [u8; 64] = self.y.retrieve().to_be_bytes().into();
        out[1..65].copy_from_slice(&x);
        out[65..129].copy_from_slice(&y);
        out
    }

    /// Parse and **fully validate** an uncompressed EC point supplied by the
    /// chip. Per ICAO 9303-11 / BSI TR-03111, a received public key must be
    /// verified before use. Without this (#156), an invalid-curve or
    /// small-subgroup point forces a predictable or zero ECDH shared secret,
    /// since the point arithmetic never references the curve `b`.
    pub fn from_uncompressed(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 129 || bytes[0] != 0x04 {
            return None;
        }
        let x_raw = U512::from_be_slice(&bytes[1..65]);
        let y_raw = U512::from_be_slice(&bytes[65..129]);
        // Coordinates must be reduced field elements (< p); a non-canonical
        // encoding (coordinate ≥ p) is rejected outright.
        let p = BpP::PARAMS.modulus().get();
        if x_raw >= p || y_raw >= p {
            return None;
        }
        let point = Self {
            x: Fe::new(&x_raw),
            y: Fe::new(&y_raw),
        };
        // Reject the identity/point-at-infinity encoding and any off-curve point.
        // brainpoolP512r1 has cofactor 1, so on-curve + non-identity ⇒ a valid
        // element of the prime-order group (no separate subgroup check needed).
        if point.is_identity() || !point.is_on_curve() {
            return None;
        }
        Some(point)
    }

    /// Check the affine point satisfies the curve equation y² = x³ + a·x + b.
    fn is_on_curve(&self) -> bool {
        let y2 = fe_mul(self.y, self.y);
        let x2 = fe_mul(self.x, self.x);
        let x3 = fe_mul(x2, self.x);
        let ax = fe_mul(curve_a(), self.x);
        let rhs = fe_add(fe_add(x3, ax), curve_b());
        y2.retrieve() == rhs.retrieve()
    }
}

// ── Projective point (Jacobian) ───────────────────────────────────────────────
//
// Variable-time reference implementation. Production PACE uses the constant-time
// RCB path (`scalar_mul_ct`); this Jacobian double-and-add is retained only as
// the trusted differential-test oracle, so it is compiled under `#[cfg(test)]`.

#[cfg(test)]
#[derive(Clone)]
struct ProjectivePoint {
    x: Fe,
    y: Fe,
    z: Fe,
}

#[cfg(test)]
impl ProjectivePoint {
    fn identity() -> Self {
        Self {
            x: Fe::ONE,
            y: Fe::ONE,
            z: Fe::ZERO,
        }
    }

    fn is_identity(&self) -> bool {
        let z: [u8; 64] = self.z.retrieve().to_be_bytes().into();
        z.iter().all(|b| *b == 0)
    }

    fn from_affine(p: &AffinePoint) -> Self {
        if p.is_identity() {
            return Self::identity();
        }
        Self {
            x: p.x,
            y: p.y,
            z: Fe::ONE,
        }
    }

    fn to_affine(&self) -> AffinePoint {
        if self.is_identity() {
            return AffinePoint::identity();
        }
        let zi = fe_inv(self.z);
        let zi2 = fe_mul(zi, zi);
        let zi3 = fe_mul(zi2, zi);
        AffinePoint {
            x: fe_mul(self.x, zi2),
            y: fe_mul(self.y, zi3),
        }
    }

    fn double(&self) -> Self {
        if self.is_identity() {
            return self.clone();
        }
        let a = curve_a();
        let xx = fe_mul(self.x, self.x);
        let yy = fe_mul(self.y, self.y);
        let zz = fe_mul(self.z, self.z);
        let yyyy = fe_mul(yy, yy);
        let x_yy = fe_add(self.x, yy);
        let s = fe_double(fe_sub(fe_sub(fe_mul(x_yy, x_yy), xx), yyyy));
        let zzzz = fe_mul(zz, zz);
        let m = fe_add(fe_triple(xx), fe_mul(a, zzzz));
        let t = fe_sub(fe_mul(m, m), fe_double(s));
        let x3 = t;
        let y3 = fe_sub(fe_mul(m, fe_sub(s, t)), fe_octuple(yyyy));
        let yz = fe_add(self.y, self.z);
        let z3 = fe_sub(fe_sub(fe_mul(yz, yz), yy), zz);
        Self {
            x: x3,
            y: y3,
            z: z3,
        }
    }

    fn add(&self, other: &Self) -> Self {
        if self.is_identity() {
            return other.clone();
        }
        if other.is_identity() {
            return self.clone();
        }
        let z1sq = fe_mul(self.z, self.z);
        let z2sq = fe_mul(other.z, other.z);
        let u1 = fe_mul(self.x, z2sq);
        let u2 = fe_mul(other.x, z1sq);
        let s1 = fe_mul(fe_mul(self.y, other.z), z2sq);
        let s2 = fe_mul(fe_mul(other.y, self.z), z1sq);
        let h = fe_sub(u2, u1);
        let r = fe_sub(s2, s1);
        let h_bytes: [u8; 64] = h.retrieve().to_be_bytes().into();
        if h_bytes.iter().all(|b| *b == 0) {
            let r_bytes: [u8; 64] = r.retrieve().to_be_bytes().into();
            return if r_bytes.iter().all(|b| *b == 0) {
                self.double()
            } else {
                Self::identity()
            };
        }
        let hh = fe_mul(h, h);
        let hhh = fe_mul(hh, h);
        let u1hh = fe_mul(u1, hh);
        let rr = fe_mul(r, r);
        let x3 = fe_sub(fe_sub(rr, hhh), fe_double(u1hh));
        let y3 = fe_sub(fe_mul(r, fe_sub(u1hh, x3)), fe_mul(s1, hhh));
        let z3 = fe_mul(fe_mul(h, self.z), other.z);
        Self {
            x: x3,
            y: y3,
            z: z3,
        }
    }
}

// ── Scalar multiplication ─────────────────────────────────────────────────────

/// Variable-time `k · p` — trusted reference oracle for the differential test
/// only. Never call this on secret scalars in production; use `scalar_mul_ct`.
#[cfg(test)]
pub fn scalar_mul_vartime(k: &[u8; 64], p: &AffinePoint) -> AffinePoint {
    let mut r = ProjectivePoint::identity();
    let proj = ProjectivePoint::from_affine(p);
    for byte in k.iter() {
        for bit in (0..8).rev() {
            r = r.double();
            if (byte >> bit) & 1 == 1 {
                r = r.add(&proj);
            }
        }
    }
    r.to_affine()
}

#[cfg(test)]
pub fn base_point_mul_vartime(k: &[u8; 64]) -> AffinePoint {
    scalar_mul_vartime(k, &generator())
}

// ── Constant-time scalar multiplication (#287) ──────────────────────────────────
//
// PACE の ephemeral 秘密スカラー (ECDH) には定数時間の乗算を用いる。上の
// `_vartime` 実装は double-and-add がスカラービットで分岐し、Jacobian の
// add/double も identity/doubling で分岐するため timing/SPA/EM 解析で秘密
// スカラーを漏らし得た。
//
// ここでは Renes–Costello–Batina 2015 の *complete* 加算公式 (add-2015-rcb,
// homogeneous projective 座標) を用いる。brainpoolP512r1 は cofactor 1 の
// 素数位数群なので、この公式は identity・二倍算・P+(−P) を含む全入力で分岐
// なしに正しい。スカラーループは double-and-add-always + subtle の定数時間
// 選択で、処理は秘密ビットに依存しない。

/// Homogeneous projective point `(X:Y:Z)`; affine `= (X/Z, Y/Z)`,
/// identity `= (0:1:0)`.
#[derive(Clone)]
struct HomPoint {
    x: Fe,
    y: Fe,
    z: Fe,
}

impl HomPoint {
    /// Constant-time select: returns `b` when `choice` is set, else `a`.
    /// No branch depends on `choice`, so no secret bit leaks via control flow.
    fn ct_select(a: &Self, b: &Self, choice: Choice) -> Self {
        Self {
            x: a.x.ct_select(&b.x, choice),
            y: a.y.ct_select(&b.y, choice),
            z: a.z.ct_select(&b.z, choice),
        }
    }

    fn identity() -> Self {
        Self {
            x: Fe::ZERO,
            y: Fe::ONE,
            z: Fe::ZERO,
        }
    }

    fn from_affine(p: &AffinePoint) -> Self {
        // Branch on the *public* base point only — never on secret material.
        if p.is_identity() {
            Self::identity()
        } else {
            Self {
                x: p.x,
                y: p.y,
                z: Fe::ONE,
            }
        }
    }

    fn to_affine(&self) -> AffinePoint {
        let z_bytes: [u8; 64] = self.z.retrieve().to_be_bytes().into();
        if z_bytes.iter().all(|b| *b == 0) {
            return AffinePoint::identity();
        }
        let zi = fe_inv(self.z);
        AffinePoint {
            x: fe_mul(self.x, zi),
            y: fe_mul(self.y, zi),
        }
    }
}

/// `b3 = 3·b` — the only extra constant the RCB complete formula needs.
fn curve_b3() -> Fe {
    fe_triple(curve_b())
}

/// Renes–Costello–Batina complete addition (add-2015-rcb). Branchless and
/// valid for all inputs, so it doubles as the point-doubling routine when
/// `p` and `q` alias.
fn rcb_add(p: &HomPoint, q: &HomPoint) -> HomPoint {
    let a = curve_a();
    let b3 = curve_b3();
    let (x1, y1, z1) = (p.x, p.y, p.z);
    let (x2, y2, z2) = (q.x, q.y, q.z);

    let mut t0 = fe_mul(x1, x2);
    let mut t1 = fe_mul(y1, y2);
    let mut t2 = fe_mul(z1, z2);
    let mut t3 = fe_add(x1, y1);
    let mut t4 = fe_add(x2, y2);
    t3 = fe_mul(t3, t4);
    t4 = fe_add(t0, t1);
    t3 = fe_sub(t3, t4);
    t4 = fe_add(x1, z1);
    let mut t5 = fe_add(x2, z2);
    t4 = fe_mul(t4, t5);
    t5 = fe_add(t0, t2);
    t4 = fe_sub(t4, t5);
    t5 = fe_add(y1, z1);
    let mut x3 = fe_add(y2, z2);
    t5 = fe_mul(t5, x3);
    x3 = fe_add(t1, t2);
    t5 = fe_sub(t5, x3);
    let mut z3 = fe_mul(a, t4);
    x3 = fe_mul(b3, t2);
    z3 = fe_add(x3, z3);
    x3 = fe_sub(t1, z3);
    z3 = fe_add(t1, z3);
    let mut y3 = fe_mul(x3, z3);
    t1 = fe_add(t0, t0);
    t1 = fe_add(t1, t0);
    t2 = fe_mul(a, t2);
    t4 = fe_mul(b3, t4);
    t1 = fe_add(t1, t2);
    t2 = fe_sub(t0, t2);
    t2 = fe_mul(a, t2);
    t4 = fe_add(t4, t2);
    t0 = fe_mul(t1, t4);
    y3 = fe_add(y3, t0);
    t0 = fe_mul(t5, t4);
    x3 = fe_mul(t3, x3);
    x3 = fe_sub(x3, t0);
    t0 = fe_mul(t3, t1);
    z3 = fe_mul(t5, z3);
    z3 = fe_add(z3, t0);

    HomPoint {
        x: x3,
        y: y3,
        z: z3,
    }
}

/// Constant-time `k · p`. Double-and-add-always: every bit performs the same
/// double + add and selects the result with a constant-time mask, so the
/// operation sequence is independent of the secret scalar.
pub fn scalar_mul_ct(k: &[u8; 64], p: &AffinePoint) -> AffinePoint {
    let base = HomPoint::from_affine(p);
    let mut r = HomPoint::identity();
    for byte in k.iter() {
        for bit in (0..8).rev() {
            r = rcb_add(&r, &r);
            let t = rcb_add(&r, &base);
            let choice = Choice::from_u8_lsb((byte >> bit) & 1);
            r = HomPoint::ct_select(&r, &t, choice);
        }
    }
    r.to_affine()
}

/// Constant-time base-point multiplication (`k · G`).
pub fn base_point_mul_ct(k: &[u8; 64]) -> AffinePoint {
    scalar_mul_ct(k, &generator())
}

/// Constant-time affine point addition `p + q` via the complete RCB formula.
///
/// Used for the PACE mapped generator `G' = s·G + H`, whose inputs are derived
/// from the secret nonce `s` and ephemeral key (#287). Unlike the affine
/// [`point_add`] reference, there is no branch on `p == q` / `p == -q` /
/// coordinate values: the complete formula handles doubling and the identity
/// uniformly. (`from_affine` / `to_affine` only branch on the identity, which a
/// uniformly random secret reaches with negligible probability — the same
/// posture as [`scalar_mul_ct`].)
pub fn point_add_ct(p: &AffinePoint, q: &AffinePoint) -> AffinePoint {
    rcb_add(&HomPoint::from_affine(p), &HomPoint::from_affine(q)).to_affine()
}

/// Variable-time affine point addition — reference oracle for the tests only.
/// Branches on the operands; production code uses [`point_add_ct`].
#[cfg(test)]
pub fn point_add(p: &AffinePoint, q: &AffinePoint) -> AffinePoint {
    if p.is_identity() {
        return q.clone();
    }
    if q.is_identity() {
        return p.clone();
    }
    let dx = fe_sub(q.x, p.x);
    let dy = fe_sub(q.y, p.y);
    let dx_b: [u8; 64] = dx.retrieve().to_be_bytes().into();
    let dy_b: [u8; 64] = dy.retrieve().to_be_bytes().into();
    let dx_zero = dx_b.iter().all(|b| *b == 0);
    let dy_zero = dy_b.iter().all(|b| *b == 0);
    if dx_zero {
        return if dy_zero {
            point_double(p)
        } else {
            AffinePoint::identity()
        };
    }
    let lam = fe_mul(dy, fe_inv(dx));
    let x3 = fe_sub(fe_sub(fe_mul(lam, lam), p.x), q.x);
    let y3 = fe_sub(fe_mul(lam, fe_sub(p.x, x3)), p.y);
    AffinePoint { x: x3, y: y3 }
}

#[cfg(test)]
fn point_double(p: &AffinePoint) -> AffinePoint {
    if p.is_identity() {
        return p.clone();
    }
    let a = curve_a();
    let x2 = fe_mul(p.x, p.x);
    let num = fe_add(fe_triple(x2), a);
    let den = fe_double(p.y);
    let lam = fe_mul(num, fe_inv(den));
    let x3 = fe_sub(fe_sub(fe_mul(lam, lam), p.x), p.x);
    let y3 = fe_sub(fe_mul(lam, fe_sub(p.x, x3)), p.y);
    AffinePoint { x: x3, y: y3 }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Encode a u64 as a 64-byte big-endian scalar.
    fn scalar64(n: u64) -> [u8; 64] {
        let mut k = [0u8; 64];
        let b = n.to_be_bytes();
        k[56..64].copy_from_slice(&b);
        k
    }

    #[test]
    fn identity_is_identity() {
        assert!(AffinePoint::identity().is_identity());
        assert!(!generator().is_identity());
    }

    #[test]
    fn scalar_mul_by_one_is_generator() {
        let k = scalar64(1);
        let g = generator();
        let result = scalar_mul_vartime(&k, &g);
        assert_eq!(result.to_uncompressed(), g.to_uncompressed());
    }

    #[test]
    fn scalar_mul_by_two_matches_point_add() {
        let g = generator();
        let k2 = scalar64(2);
        let two_g_scalar = scalar_mul_vartime(&k2, &g);
        let two_g_add = point_add(&g, &g);
        assert_eq!(two_g_scalar.to_uncompressed(), two_g_add.to_uncompressed());
    }

    #[test]
    fn scalar_mul_by_zero_is_identity() {
        let k = [0u8; 64];
        let result = scalar_mul_vartime(&k, &generator());
        assert!(result.is_identity());
    }

    #[test]
    fn point_add_commutativity() {
        let g = generator();
        let two_g = scalar_mul_vartime(&scalar64(2), &g);
        let three_g = scalar_mul_vartime(&scalar64(3), &g);
        let lhs = point_add(&two_g, &three_g);
        let rhs = point_add(&three_g, &two_g);
        assert_eq!(lhs.to_uncompressed(), rhs.to_uncompressed());
    }

    #[test]
    fn point_add_associativity() {
        let g = generator();
        let two_g = scalar_mul_vartime(&scalar64(2), &g);
        let three_g = scalar_mul_vartime(&scalar64(3), &g);
        let five_g = scalar_mul_vartime(&scalar64(5), &g);
        // (2G + 3G) + 5G
        let lhs = point_add(&point_add(&two_g, &three_g), &five_g);
        // 2G + (3G + 5G)
        let rhs = point_add(&two_g, &point_add(&three_g, &five_g));
        assert_eq!(lhs.to_uncompressed(), rhs.to_uncompressed());
    }

    #[test]
    fn scalar_mul_ct_matches_vartime() {
        // The vartime path is independently tested and trusted; the CT path
        // must agree with it on every input (differential correctness).
        let g = generator();
        let two_g = scalar_mul_vartime(&scalar64(2), &g);
        let points = [g.clone(), two_g.clone()];

        for p in points.iter() {
            // Small scalars exercise the leading-zero / low-Hamming-weight paths.
            for k in 0u64..80 {
                let s = scalar64(k);
                assert_eq!(
                    scalar_mul_ct(&s, p).to_uncompressed(),
                    scalar_mul_vartime(&s, p).to_uncompressed(),
                    "CT/vartime mismatch at k={k}"
                );
            }
        }

        // Edge and wide bit-pattern scalars.
        let n = U512::from_be_hex(N_HEX);
        let n_minus_1: [u8; 64] = n.wrapping_sub(&U512::ONE).to_be_bytes().into();
        let mut high_bit = [0u8; 64];
        high_bit[0] = 0x80;
        let wide: [[u8; 64]; 5] = [n_minus_1, [0xFF; 64], [0xAA; 64], [0x01; 64], high_bit];
        for s in wide.iter() {
            assert_eq!(
                scalar_mul_ct(s, &g).to_uncompressed(),
                scalar_mul_vartime(s, &g).to_uncompressed(),
                "CT/vartime mismatch on wide scalar {s:02x?}"
            );
        }

        // Identity base point stays identity under CT multiplication.
        let id = AffinePoint::identity();
        assert!(scalar_mul_ct(&scalar64(7), &id).is_identity());
        // k = 0 → identity.
        assert!(scalar_mul_ct(&[0u8; 64], &g).is_identity());
    }

    #[test]
    fn base_point_mul_ct_matches_vartime() {
        let k = scalar64(0x0123_4567_89ab_cdef);
        assert_eq!(
            base_point_mul_ct(&k).to_uncompressed(),
            base_point_mul_vartime(&k).to_uncompressed(),
        );
    }

    #[test]
    fn point_add_ct_matches_affine_reference() {
        let g = generator();
        let id = AffinePoint::identity();
        let pts: Vec<AffinePoint> = [1u64, 2, 3, 5, 0x0123_4567_89ab_cdef]
            .iter()
            .map(|k| scalar_mul_vartime(&scalar64(*k), &g))
            .collect();
        for p in &pts {
            for q in &pts {
                // Includes p == q (doubling) on the diagonal.
                assert_eq!(
                    point_add_ct(p, q).to_uncompressed(),
                    point_add(p, q).to_uncompressed()
                );
            }
            assert_eq!(point_add_ct(p, &id).to_uncompressed(), p.to_uncompressed());
            assert_eq!(point_add_ct(&id, p).to_uncompressed(), p.to_uncompressed());
            let neg = AffinePoint {
                x: p.x,
                y: fe_sub(Fe::ZERO, p.y),
            };
            assert!(point_add_ct(p, &neg).is_identity());
        }
        assert!(point_add_ct(&id, &id).is_identity());
    }

    #[test]
    fn point_add_with_identity_returns_other() {
        let g = generator();
        let id = AffinePoint::identity();
        let lhs = point_add(&id, &g);
        let rhs = point_add(&g, &id);
        assert_eq!(lhs.to_uncompressed(), g.to_uncompressed());
        assert_eq!(rhs.to_uncompressed(), g.to_uncompressed());
    }

    #[test]
    fn point_add_with_negation_is_identity() {
        // P + (-P) = identity. -P = (Px, p - Py) where p is the field prime.
        // -Gy = p - Gy = 0x2cff655b8586919e7eea27046451d909d92696b38f2456f43662d76ee813875fca70bcb751671fe4530355525c7c1d3756b7d3ff8492727eafdd42471d624061
        let g = generator();
        let neg_gy_hex = "2cff655b8586919e7eea27046451d909d92696b38f2456f43662d76ee813875fca70bcb751671fe4530355525c7c1d3756b7d3ff8492727eafdd42471d624061";
        let neg_g = AffinePoint {
            x: g.x,
            y: Fe::new(&U512::from_be_hex(neg_gy_hex)),
        };
        let result = point_add(&g, &neg_g);
        assert!(result.is_identity());
    }

    #[test]
    fn from_uncompressed_roundtrip() {
        let g = generator();
        let bytes = g.to_uncompressed();
        let parsed = AffinePoint::from_uncompressed(&bytes).unwrap();
        assert_eq!(parsed.to_uncompressed(), bytes);
    }

    #[test]
    fn from_uncompressed_wrong_tag_is_none() {
        let mut bytes = generator().to_uncompressed();
        bytes[0] = 0x02;
        assert!(AffinePoint::from_uncompressed(&bytes).is_none());
    }

    #[test]
    fn from_uncompressed_wrong_length_is_none() {
        assert!(AffinePoint::from_uncompressed(&[0x04; 64]).is_none());
        assert!(AffinePoint::from_uncompressed(&[]).is_none());
        assert!(AffinePoint::from_uncompressed(&[0x04; 130]).is_none());
    }

    #[test]
    fn base_point_mul_matches_scalar_mul() {
        let k = scalar64(7);
        let via_base = base_point_mul_vartime(&k);
        let via_scalar = scalar_mul_vartime(&k, &generator());
        assert_eq!(via_base.to_uncompressed(), via_scalar.to_uncompressed());
    }

    #[test]
    fn scalar_mul_additive_consistency() {
        // 5*G == 2*G + 3*G
        let g = generator();
        let five_g = scalar_mul_vartime(&scalar64(5), &g);
        let two_g = scalar_mul_vartime(&scalar64(2), &g);
        let three_g = scalar_mul_vartime(&scalar64(3), &g);
        let sum = point_add(&two_g, &three_g);
        assert_eq!(five_g.to_uncompressed(), sum.to_uncompressed());
    }

    #[test]
    fn fe_inv_roundtrip() {
        let g = generator();
        let x = g.x;
        let x_inv = fe_inv(x);
        let one: [u8; 64] = fe_mul(x, x_inv).retrieve().to_be_bytes().into();
        let mut expected = [0u8; 64];
        expected[63] = 1;
        assert_eq!(one, expected);
    }

    #[test]
    fn curve_a_non_zero() {
        let a = curve_a();
        let bytes: [u8; 64] = a.retrieve().to_be_bytes().into();
        assert!(bytes.iter().any(|b| *b != 0));
    }

    #[test]
    fn point_double_via_add_equals_scalar_two() {
        let g = generator();
        // point_add(G, G) triggers the doubling branch internally
        let doubled = point_add(&g, &g);
        let two_g = scalar_mul_vartime(&scalar64(2), &g);
        assert_eq!(doubled.to_uncompressed(), two_g.to_uncompressed());
    }

    #[test]
    fn identity_double_is_identity() {
        let id = AffinePoint::identity();
        // scalar_mul of identity: 2 * identity = identity
        let result = scalar_mul_vartime(&scalar64(2), &id);
        assert!(result.is_identity());
    }

    // ── #156: EC point validation ──────────────────────────────────────────────

    #[test]
    fn generator_is_on_curve() {
        // Confirms both GX/GY and B_HEX are correct: if B were wrong, the
        // generator (a genuine curve point) would fail the y²=x³+ax+b check.
        assert!(generator().is_on_curve());
        // And 2G, computed independently, must also satisfy the equation.
        let two_g = scalar_mul_vartime(&scalar64(2), &generator());
        assert!(two_g.is_on_curve());
    }

    #[test]
    fn from_uncompressed_rejects_off_curve_point() {
        // Take the valid generator and perturb y by 1 → no longer on the curve.
        let g = generator();
        let bad_y = fe_add(g.y, Fe::ONE);
        let bad = AffinePoint { x: g.x, y: bad_y };
        assert!(!bad.is_on_curve());
        let bytes = bad.to_uncompressed();
        assert!(AffinePoint::from_uncompressed(&bytes).is_none());
    }

    #[test]
    fn from_uncompressed_rejects_coordinate_ge_p() {
        // x-coordinate == p (the field modulus) is a non-canonical encoding and
        // must be rejected before any curve arithmetic.
        let p = BpP::PARAMS.modulus().get();
        let p_bytes: [u8; 64] = p.to_be_bytes().into();
        let mut bytes = generator().to_uncompressed();
        bytes[1..65].copy_from_slice(&p_bytes);
        assert!(AffinePoint::from_uncompressed(&bytes).is_none());
    }

    #[test]
    fn scalar_in_range_rejects_zero_and_ge_n() {
        // Zero is rejected.
        assert!(!scalar_in_range(&[0u8; 64]));
        // All-0xFF ≈ 2^512-1 > n → rejected.
        assert!(!scalar_in_range(&[0xFFu8; 64]));
        // A small non-zero scalar is accepted.
        let mut one = [0u8; 64];
        one[63] = 1;
        assert!(scalar_in_range(&one));
        // n itself must be rejected (range is [1, n)).
        let n: [u8; 64] = U512::from_be_hex(N_HEX).to_be_bytes().into();
        assert!(!scalar_in_range(&n));
        // n-1 is the largest valid scalar.
        let n_minus_1: [u8; 64] = U512::from_be_hex(N_HEX)
            .wrapping_sub(&U512::ONE)
            .to_be_bytes()
            .into();
        assert!(scalar_in_range(&n_minus_1));
    }

    #[test]
    fn from_uncompressed_rejects_identity_encoding() {
        // All-zero coordinates (0x04 || 0…0 || 0…0) decode to the identity,
        // which must never be accepted as a peer public key.
        let bytes = AffinePoint::identity().to_uncompressed();
        assert!(AffinePoint::from_uncompressed(&bytes).is_none());
    }
}
