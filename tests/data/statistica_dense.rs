use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn dense_statistics_read_contiguous_offset_and_strided_values_without_flattening() {
    equivalent(
        r#"
<< arr
<< stat
numbers := [4r 1r 4r 3r]
contiguous := form [4n] numbers
offset := arr.sect [2n] [4n] (form [6n] [99r 4r 1r 4r 3r 99r])
strided := arr.diag (form [4n 4n] [4r 99r 99r 99r 99r 1r 99r 99r 99r 99r 4r 99r 99r 99r 99r 3r])
summary(a:array[r]) := (stat.mean a, stat.var a, stat.median a, stat.rank a, stat.rollmin 2n a, stat.lag 1n a, stat.diff 1n a)
!^ =>
    ! print (summary contiguous)
    ! print (summary offset)
    ! print (summary strided)
    ! print (stat.cov strided numbers, stat.wmean [1r 0r 3r 0r] offset)
"#,
        Outcome::Ok(concat!(
            "(?1 3, ?1 1.5, ?1 3.5, [7/2 1 7/2 2], [1 1 3], [?0 ?1 4 ?1 1 ?1 4], [-3 3 -1])
",
            "(?1 3, ?1 1.5, ?1 3.5, [7/2 1 7/2 2], [1 1 3], [?0 ?1 4 ?1 1 ?1 4], [-3 3 -1])
",
            "(?1 3, ?1 1.5, ?1 3.5, [7/2 1 7/2 2], [1 1 3], [?0 ?1 4 ?1 1 ?1 4], [-3 3 -1])
",
            "(?1 1.5, ?1 4)
",
        )),
        &[],
    );
}

#[test]
fn dense_statistical_ties_return_the_original_representation() {
    equivalent(
        r#"
<< arr
<< stat
d := arr.diag (form [3n 3n] [2.00d 99d 99d 99d 2.0d 99d 99d 99d 3.500d])
!^ =>
    ! print (stat.mode d, stat.freq d, stat.cummin d, stat.rollmin 2n d, stat.lead 1n d)
"#,
        Outcome::Ok(
            "([2.00], [(2.00, 2) (3.500, 1)], [2.00 2.00 2.00], [2.00 2.0], [?1 2.0 ?1 3.500 ?0])
",
        ),
        &[],
    );
}

#[test]
fn dense_rank_validation_still_precedes_probability_and_pair_length() {
    let script = |matrix| {
        format!(
            r#"
<< stat
a := form [2n] [1q 2q]
b := {matrix}
!^ =>
    ! print "began"
    ! print stat.wquantile -1q a b
"#
        )
    };
    equivalent(
        &script("form [1n 1n] [1q]"),
        Outcome::fault(
            "began
",
            &["rank-one dense array"],
        ),
        &[],
    );
    equivalent(
        &script("form [1n] [1q]"),
        Outcome::fault(
            "began
",
            &["statistical probability must be between 0 and 1"],
        ),
        &[],
    );
}

#[test]
fn covariance_of_one_dense_alias_does_not_admit_two_boxed_input_buffers() {
    equivalent(
        include_str!("../../tests/fixtures/statistics/dense-covariance.flx"),
        Outcome::Ok(
            "?1 5333333/4
",
        ),
        &[("FLUX_MAX_MEMORY", "300000")],
    );
}
