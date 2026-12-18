//! error+test_util: the world's kernel is given twice
#![allow(non_camel_case_types)]
#[derive(Clone)] struct O; impl worldports_host::Observer for O {} fn main() { let _ = worldports_host::observed! { observer: O, kernel: worldports_host::Linux }; }
