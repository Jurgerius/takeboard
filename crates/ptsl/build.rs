//! Generates the PTSL gRPC client from `proto/PTSL.proto`.
//!
//! The proto file is part of the Avid Pro Tools Scripting SDK and is confidential, so it is
//! never committed. Its location defaults to `<workspace>/proto/PTSL.proto` and can be
//! overridden with the `PTSL_PROTO` environment variable.
//!
//! Besides the prost/tonic code, the script emits `enum_aliases.rs`: a table of every enum
//! value name in the proto (including `allow_alias` duplicates such as `TS_TransportRecording`
//! and `TState_TransportRecording`). prost keeps only one Rust variant per number, so the
//! table is what lets the JSON parser accept both the old and the new spelling.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use prost::Message as _;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PTSL_PROTO");

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let proto = match std::env::var_os("PTSL_PROTO") {
        Some(p) => PathBuf::from(p),
        None => manifest_dir.join("../../proto/PTSL.proto"),
    };
    println!("cargo:rerun-if-changed={}", proto.display());

    if !proto.is_file() {
        panic!(
            "\n\nPTSL.proto not found at {}\n\n\
             TakeBoard needs PTSL.proto from the Avid Pro Tools Scripting SDK.\n\
             Download the SDK from https://developer.avid.com (Pro Tools Scripting SDK),\n\
             then copy `Source/PTSL.proto` to `proto/PTSL.proto` in this repository,\n\
             or point the PTSL_PROTO environment variable at it.\n\
             The file is confidential: never commit it.\n",
            proto.display()
        );
    }

    let include_dir = proto.parent().unwrap_or(Path::new(".")).to_path_buf();
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let fds_path = out_dir.join("ptsl_descriptor.bin");

    let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc is available");
    let mut config = prost_build::Config::new();
    config.protoc_executable(protoc);
    // Keep the SDK's documentation text out of generated code (and out of any rustdoc output).
    config.disable_comments(["."]);

    tonic_prost_build::configure()
        // The server half is used only by the mock PTSL server in unit tests.
        .build_server(true)
        .build_client(true)
        .disable_comments(["ptsl.PTSL"])
        .file_descriptor_set_path(&fds_path)
        .compile_with_config(config, &[&proto], &[&include_dir])
        .unwrap_or_else(|e| panic!("failed to compile {}: {e}", proto.display()));

    write_enum_aliases(&fds_path, &out_dir.join("enum_aliases.rs"));
}

/// Writes a sorted `(enum_name, value_name, number, declaration_index)` table for all
/// top-level enums.
fn write_enum_aliases(fds_path: &Path, out: &Path) {
    let bytes = std::fs::read(fds_path).expect("read file descriptor set");
    let fds = prost_types::FileDescriptorSet::decode(bytes.as_slice())
        .expect("decode file descriptor set");

    let mut rows: Vec<(String, String, i32, usize)> = Vec::new();
    for file in &fds.file {
        for e in &file.enum_type {
            let enum_name = e.name().to_string();
            for (i, v) in e.value.iter().enumerate() {
                rows.push((enum_name.clone(), v.name().to_string(), v.number(), i));
            }
        }
    }
    rows.sort();

    let mut src =
        String::from("/// Generated from PTSL.proto by build.rs. Sorted by (enum, value name).\n");
    src.push_str("pub(crate) static ENUM_ALIASES: &[(&str, &str, i32, usize)] = &[\n");
    for (e, v, n, i) in &rows {
        writeln!(src, "    ({e:?}, {v:?}, {n}, {i}),").unwrap();
    }
    src.push_str("];\n");
    std::fs::write(out, src).expect("write enum_aliases.rs");
}
