//! Deterministic property tests for historical `zug-sys` bugs
//! (BUG-18: COM apartment ownership classification partition).

use zug_sys::com::{
    classify_hresult, should_uninitialize, ComInitOutcome, RPC_E_CHANGED_MODE_CODE, S_FALSE_CODE,
    S_OK_CODE,
};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_i32(&mut self) -> i32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as i32
    }
}

/// BUG-18: `classify_hresult` forms an exact partition over all `i32` HRESULTs,
/// and `should_uninitialize` is true iff the call owns the apartment (`S_OK` or
/// `S_FALSE`), never for `RPC_E_CHANGED_MODE` or any error HRESULT.
#[test]
fn prop_com_apartment_ownership_partition() {
    assert_eq!(classify_hresult(S_OK_CODE), ComInitOutcome::Owned);
    assert!(should_uninitialize(S_OK_CODE));

    assert_eq!(classify_hresult(S_FALSE_CODE), ComInitOutcome::Owned);
    assert!(should_uninitialize(S_FALSE_CODE));

    assert_eq!(
        classify_hresult(RPC_E_CHANGED_MODE_CODE),
        ComInitOutcome::NotOwned
    );
    assert!(!should_uninitialize(RPC_E_CHANGED_MODE_CODE));

    let mut rng = SplitMix64(0xC018_0018);
    for _ in 0..1_000 {
        let hr = rng.next_i32();
        let outcome = classify_hresult(hr);
        let owned = hr == S_OK_CODE || hr == S_FALSE_CODE;
        let changed_mode = hr == RPC_E_CHANGED_MODE_CODE;
        assert_eq!(outcome == ComInitOutcome::Owned, owned);
        assert_eq!(outcome == ComInitOutcome::NotOwned, changed_mode);
        assert_eq!(outcome == ComInitOutcome::Failed, !owned && !changed_mode);
        assert_eq!(should_uninitialize(hr), owned);
    }
}
