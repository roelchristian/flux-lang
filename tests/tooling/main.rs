#[path = "../support/mod.rs"]
mod support;

mod aesthetics;
mod applicatio;
mod backend_audit;
mod canon;
mod captura_ii;
mod cli;
mod compositio;
mod constantia;
#[cfg(not(feature = "vm-only-qualification"))]
mod consummatio_semantics;
mod derivatio;
mod electio;
mod elevatio;
mod instrumenta;
mod layout;
mod mathematica;
mod nucleus_iii;
mod operation_catalogue;
mod radix;
mod repl;

mod puncta;

mod ordinatio;
mod syntax_policy;

mod transitus_structural;

#[cfg(feature = "backend-audit")]
mod probatio_reference;

mod vocatio_formals;

#[cfg(feature = "vm-only-qualification")]
mod vm_only_qualification;

#[cfg(not(feature = "vm-only-qualification"))]
mod consummatio_map;

#[cfg(not(feature = "vm-only-qualification"))]
mod consummatio_sort;

#[cfg(not(feature = "vm-only-qualification"))]
mod consummatio_routes;

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
mod consummatio_sequence_bind;

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
mod consummatio_join;

#[cfg(all(feature = "backend-audit", not(feature = "vm-only-qualification")))]
mod consummatio_filter;
