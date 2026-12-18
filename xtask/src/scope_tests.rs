//! The `scope` lane's own tests: a planted mistake of each kind, seen refused, beside the form
//! of it that is allowed.

use crate::scope::{DEPENDENCIES, Source, Used, build_script, c_library_defines, links, lock, manifest, source, unused};

/// What `source` says of `text` as a file of a shipping crate.
fn shipped(text: &str) -> Vec<String> {
    source("crates/worldports-host/src/planted.rs", text, false, &mut Used::new())
}

#[test]
fn a_dependency_off_the_list_is_refused_in_every_table() {
    let planted = r#"
[package]
name = "planted"
links = "ibverbs"

[dependencies]
libc.workspace = true
thiserror = { workspace = true, features = [
    "std",
] }
rdma-core-sys = "0.1"
verbs = { version = "0.9" }
fast = { package = "openssl-sys", version = "0.10" }

[build-dependencies]
bindgen = "0.72"

[target.'cfg(target_os = "linux")'.dev-dependencies.spdk]
version = "0.1"

[dev-dependencies.hidden]
package = "liburing_sys"
"#;
    let mut used = Used::new();
    let refused = manifest("planted/Cargo.toml", planted, &mut used);
    let said = |name: &str, why: &str| refused.iter().any(|line| line.contains(&format!("`{name}`")) && line.contains(why));
    assert!(said("rdma-core-sys", "is a binding crate"), "{refused:#?}");
    assert!(said("openssl-sys", "is a binding crate"), "{refused:#?}");
    assert!(said("liburing_sys", "is a binding crate"), "{refused:#?}");
    for name in ["verbs", "fast", "bindgen", "spdk", "hidden"] {
        assert!(said(name, "is not on the lane's list"), "{name}: {refused:#?}");
    }
    assert!(
        refused.iter().any(|line| line.contains("declares a native library it links") && line.contains("ibverbs")),
        "{refused:#?}"
    );
    // The two it may have are not refused, and a value over several lines names no dependency.
    assert_eq!(refused.len(), 9, "{refused:#?}");
    assert_eq!(used.into_iter().collect::<Vec<_>>(), ["libc", "thiserror"]);
}

#[test]
fn a_binding_crate_deep_in_the_tree_is_refused() {
    let planted = "[[package]]\nname = \"libc\"\nversion = \"0.2.178\"\n\n[[package]]\nname = \"rdma-core-sys\"\n\n[[package]]\nname = \"windows-sys\"\n";
    let refused = lock("Cargo.lock", planted, &mut Used::new());
    assert_eq!(refused, ["Cargo.lock: `rdma-core-sys` is a binding crate of a library, in the tree of dependencies"]);
    let metadata = r#"{"packages":[{"name":"childsafe","links":"childsafe"},{"name":"quiet","links":null},{"name":"verbs","links":"ibverbs"}]}"#;
    assert_eq!(links(metadata, &mut Used::new()), ["a package in the tree of dependencies links the native library `ibverbs`"]);
}

#[test]
fn a_foreign_function_of_another_library_is_refused() {
    let planted = r#"
        #[link(name = "ibverbs")]
        unsafe extern "C" {
            fn ibv_post_send(qp: *mut c_void, wr: *mut c_void, bad: *mut *mut c_void) -> c_int;
            #[link_name = "ibv_get_device_list"]
            fn devices(count: *mut c_int) -> *mut *mut c_void;
            static mut spdk_env_opts: c_int;
            safe fn getpid() -> c_int;
        }
        fn inside_a_body() {
            extern "C" {
                fn rdma_create_id(channel: *mut c_void) -> c_int;
            }
            later! { extern { fn nvme_probe(callback: extern "C" fn(*mut c_void)); } }
        }
        // A function of this crate's with the C convention declares nothing.
        unsafe extern "C" fn callback(_: *mut c_void) {}
        extern crate alloc;
    "#;
    let read = Source::read(planted).expect("Rust");
    assert_eq!(read.link_attributes, [r#"#[link(name="ibverbs")]"#]);
    assert_eq!(read.foreign, ["ibv_post_send", "ibv_get_device_list", "spdk_env_opts", "getpid", "rdma_create_id", "nvme_probe"]);
    let refused = shipped(planted);
    assert_eq!(refused.len(), 6, "{refused:#?}");
    assert!(refused[0].contains("links a library"), "{refused:#?}");
    for name in ["ibv_post_send", "ibv_get_device_list", "spdk_env_opts", "rdma_create_id", "nvme_probe"] {
        assert!(
            refused.iter().any(|line| line.contains(&format!("the foreign `{name}`, which the C library does not define"))),
            "{name}: {refused:#?}"
        );
    }
    // A test's file is held to the same: its fixtures are loaded, never declared.
    assert_eq!(source("tests/world/world-tests/world/planted.rs", planted, true, &mut Used::new()).len(), 6);
    // What the crates declare today is the C library's.
    for name in ["__errno_location", "mmap", "madvise", "pidfd_spawn", "getaddrinfo_a", "gai_suspend", "gai_error", "gai_cancel", "_Fork"] {
        assert!(c_library_defines(name), "{name}");
    }
    // One the C library keeps in its static part is allowed by name, with the reason.
    let mut used = Used::new();
    assert!(source("crates/worldports/src/planted.rs", "unsafe extern \"C\" { safe fn pthread_atfork() -> c_int; }", false, &mut used).is_empty());
    assert_eq!(used.into_iter().collect::<Vec<_>>(), ["pthread_atfork"]);
}

#[test]
fn a_build_script_that_links_is_refused() {
    let planted = r#"fn main() { println!("cargo::rustc-link-lib=ibverbs"); println!("cargo:rustc-link-search=native=/opt/rdma/lib"); }"#;
    let refused = build_script("crates/worldports-host/build.rs", planted, &mut Used::new());
    assert_eq!(refused.len(), 2, "{refused:#?}");
    assert!(refused[0].contains("prints `rustc-link-lib`") && refused[1].contains("prints `rustc-link-search`"), "{refused:#?}");
    // The toys' build script may say where its libraries are, and may link none.
    let mut used = Used::new();
    let refused = build_script("tests/world/world-tests/build.rs", planted, &mut used);
    assert_eq!(refused.len(), 1, "{refused:#?}");
    assert!(refused[0].contains("prints `rustc-link-lib`"), "{refused:#?}");
    assert_eq!(used.len(), 1);
    assert!(build_script("crates/worldports-host/build.rs", r#"fn main() { println!("cargo::rerun-if-changed=build.rs"); }"#, &mut Used::new()).is_empty());
}

#[test]
fn a_library_named_in_source_is_refused_outside_tests_and_docs() {
    let planted = r#"
        /// Opens the verbs library, `libibverbs.so.1`: a name in a doc is an example.
        #[doc = "As is `libspdk_nvme.so.14`."]
        fn open<L: Loader>(loader: &L) {
            let _c_library = loader.in_process(c"libc.so.6");
            let _verbs = unsafe { loader.open(c"libibverbs.so.1", LoadFlags::standard()) };
        }
        const DRIVER: &str = "/usr/lib/x86_64-linux-gnu/libspdk_nvme.so";
        const SAID: &str = "libnone.so.9: cannot open shared object file";
        #[cfg(test)]
        const MEMBERS: [&CStr; 2] = [c"libtoy_a.so.1", c"libtoy_b.so.1"];
        #[cfg(test)]
        mod tests {
            fn a_test() {
                let _ = c"libquotes.so.1";
            }
        }
        static AFTER: &CStr = c"librdmacm.so.1";
    "#;
    let read = Source::read(planted).expect("Rust");
    assert_eq!(read.sonames, ["libc.so.6", "libibverbs.so.1", "libspdk_nvme.so", "librdmacm.so.1"]);
    let refused = shipped(planted);
    assert_eq!(refused.len(), 3, "{refused:#?}");
    for name in ["libibverbs.so.1", "libspdk_nvme.so", "librdmacm.so.1"] {
        assert!(
            refused.iter().any(|line| line.contains(&format!("names the library `{name}`, which is not the C runtime's"))),
            "{name}: {refused:#?}"
        );
    }
    // A test's file names what it likes: the libraries it loads are its fixtures.
    assert!(source("crates/worldports-host/src/loader/set_tests.rs", planted, true, &mut Used::new()).is_empty());
    // A file that is a test's as a whole.
    assert!(shipped("#![cfg(test)]\nconst VERBS: &CStr = c\"libibverbs.so.1\";").is_empty());
}

#[test]
fn an_allowance_nothing_uses_is_refused() {
    let none = unused(&Used::new());
    assert!(none.len() > DEPENDENCIES.len());
    assert!(none.contains(&String::from("DEPENDENCIES allows `libc`, which nothing uses: remove it")), "{none:#?}");
    let mut used = Used::new();
    let _ = manifest("Cargo.toml", "[dependencies]\nlibc = \"0.2\"\n", &mut used);
    assert!(!unused(&used).iter().any(|line| line.contains("`libc`")));
}
