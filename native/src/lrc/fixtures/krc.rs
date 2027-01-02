use super::*;

#[test]
fn krc_instrumental_and_gap() {
    let s = parse_krc_full("[1000,1000]<0,1000,0>\u{266a}\n[3000,2000]<0,500,0>Alpha <1000,600,0>bravo");
    assert_no_orphan(&s);
}
