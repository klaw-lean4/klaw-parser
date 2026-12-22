//! INV-10 positive & negative boundary regression tests for `num-bigint` 0.5.1 + `Ratio<BigInt>` (#35).

use ksem_front::karith::{krw, number};
use ksem_front::py::V;
use num_bigint::BigInt;
use std::str::FromStr;

fn dumps(v: &V) -> String {
    let mut out = String::new();
    v.dumps(&mut out);
    out
}

fn repr(v: &V) -> String {
    let mut out = String::new();
    v.repr(&mut out);
    out
}

#[test]
fn inv10_positive_bigint_051_arbitrary_precision_krw_ratio_and_v_int() {
    // 1. Beyond i128::MAX (~3.40e38): 48-digit KRW amount with multi-unit accumulation
    let huge_jo = "999,999,999,999,999,999,999,999,999,999,999,999조 9,999억 9,999만 9,999";
    let got_huge = krw(huge_jo).expect("48-digit KRW amount must parse cleanly");
    let expected_huge =
        BigInt::from_str("999999999999999999999999999999999999999999999999").unwrap();
    assert_eq!(got_huge, expected_huge);

    // 2. Exact fractional Korean unit scaling via Ratio<num_bigint::BigInt>
    assert_eq!(krw("0.0001만").unwrap(), BigInt::from(1));
    assert_eq!(krw("0.12345678억").unwrap(), BigInt::from(12_345_678));
    assert_eq!(
        krw("1.000000000001조").unwrap(),
        BigInt::from(1_000_000_000_001i64)
    );

    // 3. GCD reduction on >128-bit numerator/denominator in number() rate & decimal fractions
    let got_rate = number(
        "1,000,000,000,000,000,000,000,000,000,000,000,000,000분의 250000000000000000000000000000000000000",
    )
    .expect("large rate must reduce via Ratio<BigInt> GCD");
    assert_eq!(
        got_rate,
        V::List(vec![V::s("num"), V::i(1), V::i(4), V::s("rate")])
    );

    assert_eq!(
        number("0.125%"),
        Some(V::List(vec![V::s("num"), V::i(1), V::i(800), V::s("rate")]))
    );

    let big_dec = number("1234567890123456789012345678901234567890.5")
        .expect("40-digit half-integer decimal must parse");
    let expected_num =
        BigInt::from_str("2469135780246913578024691357802469135781").unwrap();
    assert_eq!(
        big_dec,
        V::List(vec![V::s("num"), V::Int(expected_num), V::i(2), V::s("")])
    );

    // 4. V::Int(BigInt) JSON dumps and Python repr preserve sign, zero, and arbitrary precision
    let neg_huge =
        BigInt::from_str("-170141183460469231731687303715884105728999999").unwrap();
    assert_eq!(dumps(&V::Int(BigInt::from(0))), "0");
    assert_eq!(repr(&V::Int(BigInt::from(0))), "0");
    assert_eq!(
        dumps(&V::Int(neg_huge.clone())),
        "-170141183460469231731687303715884105728999999"
    );
    assert_eq!(
        repr(&V::Int(neg_huge)),
        "-170141183460469231731687303715884105728999999"
    );
}

#[test]
fn inv10_negative_sub_won_fractions_zero_denominators_and_malformed_units_rejected() {
    // 1. Sub-won fractional remainders (!total.denom().is_one()) must fail closed instead of truncating
    for sub_won in [
        "0.5",
        "1.25",
        "0.00001만",
        "0.000000001억",
        "0.0000000000001조",
    ] {
        assert!(
            krw(sub_won).is_err(),
            "sub-won fractional amount must be rejected: {sub_won}"
        );
    }
    assert_eq!(number("0.5원"), None);
    assert_eq!(number("0.00001만원"), None);

    // 2. Zero denominators in rate expressions must return None without Ratio::new division-by-zero panic
    for zero_den in ["0분의 5", "0만분의 1", "0억분의 3", "0,000분의 7"] {
        assert_eq!(
            number(zero_den),
            None,
            "zero denominator rate must return None: {zero_den}"
        );
    }

    // 3. Reversed/duplicate units and malformed comma groupings must fail closed
    for malformed in [
        "",
        "12,34",
        "1,2345만",
        "1만2억",
        "1억2조",
        "1백2천",
        "0조억",
    ] {
        assert!(
            krw(malformed).is_err(),
            "malformed KRW input must be rejected: {malformed}"
        );
    }
    assert_eq!(number("12,34분의 1"), None);
    assert_eq!(number("만원"), None);
}
