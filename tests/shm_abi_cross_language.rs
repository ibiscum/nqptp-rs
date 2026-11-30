use nqptp_rs::shm::{NQPTP_SHM_STRUCTURES_VERSION, ShmMappedSegment, ShmStructureSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn unique_interface(prefix: &str) -> String {
    format!(
        "/nqptp-rs-cabi-{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before epoch")
            .as_nanos()
    )
}

fn c_compiler() -> Option<&'static str> {
    for candidate in ["cc", "gcc", "clang"] {
        if Command::new(candidate).arg("--version").output().is_ok() {
            return Some(candidate);
        }
    }
    None
}

fn write_temp_source(prefix: &str, source: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "nqptp-rs-{prefix}-{}-{}.c",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before epoch")
            .as_nanos()
    ));
    fs::write(&path, source).expect("failed to write C source");
    path
}

fn compile_c_binary(compiler: &str, source_path: &Path, prefix: &str) -> PathBuf {
    let mut output = std::env::temp_dir();
    output.push(format!(
        "nqptp-rs-{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before epoch")
            .as_nanos()
    ));
    let compile = Command::new(compiler)
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Werror")
        .arg(source_path)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("failed to invoke C compiler");
    if !compile.status.success() {
        panic!(
            "C compiler failed: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
    }
    output
}

#[test]
fn rust_and_c_share_shm_layout_and_values() {
    let Some(compiler) = c_compiler() else {
        eprintln!("no C compiler available; skipping cross-language ABI test");
        return;
    };

    let c_reader_source = r#"
        #include <stdint.h>
        #include <stddef.h>
        #include <stdio.h>
        #include <stdlib.h>

        typedef struct {
          uint64_t master_clock_id;
          uint64_t local_time;
          uint64_t local_to_master_time_offset;
          uint64_t clock_change_offset;
          uint64_t master_clock_start_time;
        } shm_structure_set;

        struct shm_structure {
          uint16_t version;
          shm_structure_set main;
          shm_structure_set secondary;
        };

        _Static_assert(sizeof(shm_structure_set) == 40, "shm_structure_set size mismatch");
        _Static_assert(_Alignof(shm_structure_set) == 8, "shm_structure_set alignment mismatch");
        _Static_assert(sizeof(struct shm_structure) == 88, "shm_structure size mismatch");
        _Static_assert(_Alignof(struct shm_structure) == 8, "shm_structure alignment mismatch");
        _Static_assert(offsetof(struct shm_structure, version) == 0, "version offset mismatch");
        _Static_assert(offsetof(struct shm_structure, main) == 8, "main offset mismatch");
        _Static_assert(offsetof(struct shm_structure, secondary) == 48, "secondary offset mismatch");

        int main(int argc, char **argv) {
          if (argc != 2) return 2;
          FILE *f = fopen(argv[1], "rb");
          if (!f) return 3;
          struct shm_structure s;
          if (fread(&s, sizeof(s), 1, f) != 1) {
            fclose(f);
            return 4;
          }
          fclose(f);
          printf("%u %llu %llu %llu %llu %llu %llu\n",
                 (unsigned)s.version,
                 (unsigned long long)s.main.master_clock_id,
                 (unsigned long long)s.main.local_time,
                 (unsigned long long)s.main.local_to_master_time_offset,
                 (unsigned long long)s.main.clock_change_offset,
                 (unsigned long long)s.main.master_clock_start_time,
                 (unsigned long long)s.secondary.master_clock_id);
          return 0;
        }
    "#;

    let c_writer_source = r#"
        #include <stdint.h>
        #include <stdio.h>

        typedef struct {
          uint64_t master_clock_id;
          uint64_t local_time;
          uint64_t local_to_master_time_offset;
          uint64_t clock_change_offset;
          uint64_t master_clock_start_time;
        } shm_structure_set;

        struct shm_structure {
          uint16_t version;
          shm_structure_set main;
          shm_structure_set secondary;
        };

        int main(int argc, char **argv) {
          if (argc != 2) return 2;
          FILE *f = fopen(argv[1], "r+b");
          if (!f) return 3;
          struct shm_structure s = {0};
          s.version = 11;
          s.main.master_clock_id = 0x1122334455667788ULL;
          s.main.local_time = 500;
          s.main.local_to_master_time_offset = 600;
          s.main.clock_change_offset = 700;
          s.main.master_clock_start_time = 800;
          s.secondary = s.main;
          if (fwrite(&s, sizeof(s), 1, f) != 1) {
            fclose(f);
            return 4;
          }
          fclose(f);
          return 0;
        }
    "#;

    let reader_source_path = write_temp_source("abi-reader", c_reader_source);
    let writer_source_path = write_temp_source("abi-writer", c_writer_source);
    let reader_bin = compile_c_binary(compiler, &reader_source_path, "abi-reader");
    let writer_bin = compile_c_binary(compiler, &writer_source_path, "abi-writer");

    let interface = unique_interface("interop");
    let mut segment = ShmMappedSegment::create_or_open(&interface).expect("segment create");
    segment
        .update_master_clock_info(Some(ShmStructureSet {
            master_clock_id: 0xAABBCCDDEEFF0011,
            local_time: 101,
            local_to_master_time_offset: 202,
            clock_change_offset: 303,
            master_clock_start_time: 404,
        }))
        .expect("segment update");

    let reader_output = Command::new(&reader_bin)
        .arg(segment.backing_path())
        .output()
        .expect("reader should execute");
    assert!(
        reader_output.status.success(),
        "reader failed: {}",
        String::from_utf8_lossy(&reader_output.stderr)
    );
    let stdout = String::from_utf8(reader_output.stdout).expect("utf8 output");
    let tokens = stdout.split_whitespace().collect::<Vec<_>>();
    assert_eq!(tokens.len(), 7, "unexpected reader output: {stdout}");
    assert_eq!(
        tokens[0].parse::<u16>().expect("version parse"),
        NQPTP_SHM_STRUCTURES_VERSION
    );
    assert_eq!(tokens[1], "12302652060662169617"); // 0xAABBCCDDEEFF0011
    assert_eq!(tokens[2], "101");
    assert_eq!(tokens[3], "202");
    assert_eq!(tokens[4], "303");
    assert_eq!(tokens[5], "404");
    assert_eq!(tokens[6], "12302652060662169617");

    let writer_output = Command::new(&writer_bin)
        .arg(segment.backing_path())
        .output()
        .expect("writer should execute");
    assert!(
        writer_output.status.success(),
        "writer failed: {}",
        String::from_utf8_lossy(&writer_output.stderr)
    );

    let snapshot = segment.snapshot();
    assert_eq!(snapshot.version, NQPTP_SHM_STRUCTURES_VERSION);
    assert_eq!(snapshot.main.master_clock_id, 0x1122334455667788);
    assert_eq!(snapshot.main.local_time, 500);
    assert_eq!(snapshot.main.local_to_master_time_offset, 600);
    assert_eq!(snapshot.main.clock_change_offset, 700);
    assert_eq!(snapshot.main.master_clock_start_time, 800);
    assert_eq!(snapshot.main, snapshot.secondary);

    segment.unlink().expect("segment cleanup");
    let _ = fs::remove_file(reader_source_path);
    let _ = fs::remove_file(writer_source_path);
    let _ = fs::remove_file(reader_bin);
    let _ = fs::remove_file(writer_bin);
}
