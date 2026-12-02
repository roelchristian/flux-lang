//! Native namespace projections of the authoritative builtin catalogue.
use super::{lookup, REGISTRY};

// Native exports are explicit; some qualified aliases are only for dispatch.
// Form the registry key from the namespace and the member, and read its arity there.
type Member = (&'static str, &'static str);
macro_rules! exports {
    ($module:literal: $($member:literal),* $(,)?) => {
        &[$(($member, concat!($module, ".", $member))),*]
    };
}

const IO: &[Member] = exports!(
    "io": "print", "println", "readln", "read",
    "write", "exists", "read_csv", "write_csv"
);
const CSV: &[Member] = exports!("csv": "read", "write", "decode", "encode");
const TABLE: &[Member] = exports!(
    "df": "agg", "extend", "semi", "anti", "union",
    "distinct", "select", "structural", "dropna", "fill", "present",
    "sort", "concat", "take", "drop", "right", "full", "cross", "asof", "explain", "profile",
    "countby", "ndistinctby", "sumby", "prodby", "meanby", "medianby", "quantileby", "varby", "sdby", "minby", "maxby", "firstby", "lastby", "allby", "anyby", "covby", "corby", "rownum", "rank", "denserank", "lag", "lead", "cumsum", "rollmean", "explode", "unpivot", "pivot", "schema", "describe"
);
// Preserve the historical import as an alias for the established surface;
// the Tabula II additions are canonical in df (or query).
const LEGACY_TABLE: &[Member] = exports!(
    "table": "agg", "extend", "semi", "anti", "union",
    "distinct", "select", "structural", "dropna", "fill", "present",
    "sort", "concat", "take", "drop"
);
const STATISTICS: &[Member] = exports!("stat": "avg", "pct");
const LEGACY_STATISTICS: &[Member] = exports!("stats": "avg", "mean", "pct", "sd", "cor");

const OPT: &[Member] = exports!(
    "opt": "map", "bind", "result", "ap", "collect", "traverse",
    "or_else", "filter", "fold", "join", "zip", "guard", "lift2"
);
const RES: &[Member] = exports!(
    "res": "map", "bind", "maperr", "collect", "partition", "ok", "optional", "ap", "traverse", "bimap", "join", "lift2"
);
const ACTIONS: &[Member] = exports!(
    "act": "pure", "map", "ap", "bind", "collect", "traverse", "map_result", "bind_result",
           "traverse_result", "ap_result", "collect_result", "map_optional", "bind_optional",
           "ap_optional", "traverse_optional", "collect_optional", "join", "lift2"
);
const SEQUENCE: &[Member] = exports!("seq": "ap", "bind", "collect", "traverse", "join", "lift2");
const FS: &[Member] = exports!("fs": "ls", "mkdir", "base", "join", "exists");
const SYS: &[Member] = exports!("sys": "args", "env", "pid");
const STR: &[Member] = exports!(
    "str": "upper", "lower", "trim", "split", "join",
           "graphemes", "grapheme_count", "nfc", "nfd", "nfkc", "nfkd"
);
const RX: &[Member] = exports!("rx": "find");
const CLOCK: &[Member] = exports!("clock": "now", "monotonic");
const DT: &[Member] = exports!("dt": "days", "date");
const JSON: &[Member] = exports!("json": "encode", "decode");
const ARR: &[Member] = exports!(
    "arr": "reshape", "shape", "ravel", "at", "get", "map", "zip",
    "outer", "rankmap", "scan", "windows", "select", "grade", "permute",
    "axes", "sect", "red", "fold", "scana", "dot", "mul", "diag",
    "rank", "rank2", "stack", "reds", "folds", "contract", "gather", "scatter", "window", "@[]", "conv"
);

pub fn module_items(path: &str) -> Option<impl Iterator<Item = (&'static str, usize)>> {
    let registry_prefix = match path {
        "math" => Some("math."),
        "poly" => Some("poly."),
        "num" => Some("num."),
        "lin" => Some("lin."),
        "cx" => Some("cx."),
        "stat" => Some("stat."),
        "dist" => Some("dist."),
        "rng" => Some("rng."),
        "reg" => Some("reg."),
        "infer" => Some("infer."),
        "rec" => Some("rec."),
        "actres" => Some("actres."),
        "actopt" => Some("actopt."),
        "query" => Some("query."),
        "stream" => Some("stream."),
        "arrow" => Some("arrow."),
        "parquet" => Some("parquet."),
        _ => None,
    };
    let members: &[Member] = match path {
        "io" => IO,
        "rec" | "query" | "stream" | "arrow" | "parquet" | "actres" | "actopt" => &[],
        "csv" => CSV,
        "math" | "poly" | "num" | "lin" | "cx" | "dist" | "rng" | "reg" | "infer" => &[],
        "df" => TABLE,
        "table" => LEGACY_TABLE,
        "stat" => STATISTICS,
        "stats" | "statistics" => LEGACY_STATISTICS,
        "opt" => OPT,
        "res" => RES,
        "act" => ACTIONS,
        "seq" => SEQUENCE,
        "fs" => FS,
        "sys" => SYS,
        "str" => STR,
        "rx" => RX,
        "dt" => DT,
        "clock" => CLOCK,
        "json" => JSON,
        "arr" => ARR,

        _ => return None,
    };
    Some(
        members
            .iter()
            .map(|&(local, key)| {
                (
                    local,
                    lookup(key).expect("module member has registry entry").arity,
                )
            })
            .chain(REGISTRY.iter().filter_map(move |spec| {
                let local = spec.canonical.strip_prefix(registry_prefix?)?;
                Some((local, spec.arity))
            })),
    )
}
