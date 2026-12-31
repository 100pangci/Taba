"""Exercise compression CLI options with isolated synthetic fixtures."""
import argparse
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile


DEFAULT_TIMEOUT = 45.0
ZIP_ALGORITHMS = ("deflate", "deflate64", "lzma", "ppmd", "bzip2")
SEVEN_ALGORITHMS = ("lzma", "lzma2", "ppmd", "bzip2")
PYTHON_ZIP_READBACK = {"deflate", "lzma", "bzip2"}
ZIP_METHODS = {"deflate": 8, "deflate64": 9, "lzma": 14, "ppmd": 98, "bzip2": 12}
METHOD_NAMES = {
    "deflate": "Deflate",
    "deflate64": "Deflate64",
    "lzma": "LZMA",
    "lzma2": "LZMA2",
    "ppmd": "PPMd",
    "bzip2": "BZip2",
}
SYNTHETIC_PASSWORD = os.urandom(20).hex().encode("ascii") + b"\n"
WRONG_PASSWORD = os.urandom(20).hex().encode("ascii") + b"\n"


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def isolated_environment(root):
    env = dict(os.environ)
    for key in (
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "XDG_STATE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "TMPDIR",
        "TEMP",
        "TMP",
    ):
        env[key] = str(root)
    for key in (
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "TABA_UI_PROBE",
    ):
        env.pop(key, None)
    return env


def invoke(executable, root, env, timeout, args, input_bytes=b""):
    process = subprocess.run(
        [str(executable), *map(str, args), "--json"],
        cwd=root,
        env=env,
        input=input_bytes,
        capture_output=True,
        timeout=timeout,
    )
    try:
        payload = json.loads(process.stdout)
    except (UnicodeDecodeError, json.JSONDecodeError):
        payload = None
    return process, payload


def expect_success(executable, root, env, timeout, command, args, input_bytes=b""):
    process, payload = invoke(
        executable, root, env, timeout, [command, *args], input_bytes
    )
    if process.returncode != 0:
        code = (payload.get("error") or {}).get("code") if isinstance(payload, dict) else None
        require(False, f"{command} failed with exit {process.returncode}, error {code}")
    require(isinstance(payload, dict), f"{command} did not return JSON")
    require(payload.get("command") == command, f"{command} returned the wrong command")
    require(payload.get("status") == "ok", f"{command} did not report success")
    require(isinstance(payload.get("data"), dict), f"{command} returned no data")
    return process, payload["data"]


def expect_failure(executable, root, env, timeout, command, args, input_bytes=b""):
    process, payload = invoke(
        executable, root, env, timeout, [command, *args], input_bytes
    )
    require(process.returncode != 0, f"{command} unexpectedly succeeded")
    require(isinstance(payload, dict), f"{command} failure was not structured JSON")
    require(payload.get("command") == command, f"{command} returned the wrong command")
    require(payload.get("status") == "error", f"{command} did not report an error")
    require(isinstance(payload.get("error"), dict), f"{command} returned no error")
    require(bool(payload["error"].get("code")), f"{command} returned no error code")
    return process, payload["error"]


def create_args(output, sources, options=()):
    return [output, *sources, *options]


def read_zip(path):
    with zipfile.ZipFile(path) as archive:
        require(archive.testzip() is None, "Python ZIP CRC check failed")
        return {
            item.filename: archive.read(item)
            for item in archive.infolist()
            if not item.is_dir()
        }


def read_zip_metadata(path):
    with zipfile.ZipFile(path) as archive:
        return {
            item.filename: item.compress_type
            for item in archive.infolist()
            if not item.is_dir()
        }


def read_tar(path):
    with tarfile.open(path, "r:*") as archive:
        result = {}
        for item in archive.getmembers():
            if item.isfile():
                body = archive.extractfile(item)
                require(body is not None, "Python TAR member could not be opened")
                result[item.name] = body.read()
        return result


def check_payload(entries, expected_name, expected_body):
    matches = {
        name: body for name, body in entries.items() if Path(name).name == expected_name
    }
    require(len(matches) == 1, f"archive does not contain exactly one {expected_name}")
    require(next(iter(matches.values())) == expected_body, "archive content differs")


def check_method(data, algorithm):
    compression = data.get("compression")
    require(isinstance(compression, dict), "create returned no compression details")
    methods = compression.get("methods")
    require(isinstance(methods, list), "create returned no compression methods")
    expected = METHOD_NAMES[algorithm].casefold()
    require(
        any(str(method).casefold().startswith(expected) for method in methods),
        "created archive does not report the requested algorithm",
    )


def system_7z_test(tool, root, env, timeout, archive):
    process = subprocess.run(
        [tool, "t", "-y", str(archive)],
        cwd=root,
        env=env,
        input=b"",
        capture_output=True,
        timeout=timeout,
    )
    require(process.returncode == 0, "system 7z test failed")


def check_coder_properties(tool, root, env, timeout, output, method, solid):
    # An independent decoder inspects the encoded streams. ZIP/7z writers
    # can accept requests without applying every coder property.
    listing = subprocess.run(
        [tool, "l", "-slt", str(output)],
        cwd=root, env=env, input=b"", capture_output=True, timeout=timeout,
    )
    require(listing.returncode == 0, "system 7z could not list the output")
    rows = listing.stdout.decode("utf-8", errors="replace").splitlines()
    methods = [v.removeprefix("Method = ").casefold() for v in rows if v.startswith("Method = ")]
    require(methods and methods[0].split()[0] == method.casefold(),
            f"unexpected coder or dictionary for {output.name}")
    if solid:
        require("Solid = +" in rows and "Blocks = 1" in rows and rows.count("Block = 0") == 2,
                "the two files did not share one solid block")
    elif output.suffix == ".7z":
        require("Solid = -" in rows and "Blocks = 2" in rows,
                "solid compression was not disabled")


def run_case(label, action, failures):
    try:
        action()
    except AssertionError as error:
        failures.append(label)
        print(f"FAIL {label}: {error}", flush=True)
    except subprocess.TimeoutExpired:
        failures.append(label)
        print(f"FAIL {label}: timed out", flush=True)
    except Exception as error:
        failures.append(label)
        print(f"FAIL {label}: {type(error).__name__}: {error}", flush=True)
    else:
        print(f"OK   {label}", flush=True)


def main():
    parser = argparse.ArgumentParser(
        description="Validate compression CLI behavior using temporary synthetic data."
    )
    parser.add_argument("executable", type=Path, help="path to the taba executable")
    parser.add_argument(
        "--timeout",
        type=float,
        default=DEFAULT_TIMEOUT,
        help=f"per-process timeout in seconds (default: {DEFAULT_TIMEOUT:g})",
    )
    args = parser.parse_args()
    if sys.version_info < (3, 12):
        parser.error("Python 3.12 or newer is required")
    if not 1 <= args.timeout <= 600:
        parser.error("--timeout must be between 1 and 600 seconds")
    try:
        executable = args.executable.resolve(strict=True)
    except OSError:
        parser.error("executable path does not exist")
    if not executable.is_file() or not os.access(executable, os.X_OK):
        parser.error("executable must be an executable file")
    seven_zip = shutil.which("7z") or shutil.which("7zz")
    if seven_zip is None:
        parser.error("system 7z or 7zz is required for independent archive tests")

    failures = []
    with tempfile.TemporaryDirectory(prefix="taba-verify-compression-") as folder:
        root = Path(folder).resolve()
        env = isolated_environment(root)
        source = root / "payload.bin"
        payload = bytes(range(256)) * 1024
        source.write_bytes(payload)
        volume_source = root / "volume-source.bin"
        volume_payload = random.Random(3102026).randbytes(180_000)
        volume_source.write_bytes(volume_payload)
        solid_inputs = root / "solid-inputs"
        solid_inputs.mkdir()
        (solid_inputs / "alpha.bin").write_bytes(payload * 5)
        (solid_inputs / "beta.bin").write_bytes(payload[::-1] * 5)

        for algorithm in ZIP_ALGORITHMS:
            def verify_zip(algorithm=algorithm):
                output = root / f"zip-{algorithm}.zip"
                options = ["--algorithm", algorithm, "--threads", "2", "--test-after"]
                _, data = expect_success(
                    executable,
                    root,
                    env,
                    args.timeout,
                    "create",
                    create_args(output, [source], options),
                )
                check_method(data, algorithm)
                metadata = read_zip_metadata(output)
                require(len(metadata) == 1, "ZIP member count differs")
                require(next(iter(metadata.values())) == ZIP_METHODS[algorithm],
                        "ZIP member does not use the requested algorithm")
                if algorithm in PYTHON_ZIP_READBACK:
                    check_payload(read_zip(output), source.name, payload)
                system_7z_test(seven_zip, root, env, args.timeout, output)

            readback = (
                "independent ZIP readback"
                if algorithm in PYTHON_ZIP_READBACK
                else "ZIP metadata plus system 7z readback"
            )
            run_case(f"ZIP {algorithm}, threads, test-after, {readback}", verify_zip, failures)

        for algorithm in SEVEN_ALGORITHMS:
            def verify_seven(algorithm=algorithm):
                output = root / f"seven-{algorithm}.7z"
                options = ["--algorithm", algorithm, "--threads", "2", "--solid", "--test-after"]
                if algorithm in {"lzma", "lzma2"}:
                    options.extend(["--dict-size", "1MiB"])
                _, data = expect_success(
                    executable,
                    root,
                    env,
                    args.timeout,
                    "create",
                    create_args(output, [solid_inputs], options),
                )
                check_method(data, algorithm)
                require(output.is_file(), "7z archive was not created")
                system_7z_test(seven_zip, root, env, args.timeout, output)
                # Each input is larger than the explicit 1 MiB dictionary,
                # preventing the SDK from shrinking it to a smaller input.
                suffix = ":20" if algorithm in {"lzma", "lzma2"} else ""
                check_coder_properties(seven_zip, root, env, args.timeout, output,
                                       METHOD_NAMES[algorithm] + suffix, True)

            run_case(
                f"7z {algorithm}, threads, solid, test-after, system readback",
                verify_seven,
                failures,
            )

        tar_formats = (
            ("tar", ".tar", []),
            ("tar.gz", ".tar.gz", ["--threads", "1"]),
            ("tar.bz2", ".tar.bz2", ["--threads", "2"]),
            ("tar.xz", ".tar.xz", ["--threads", "2"]),
        )
        for format_name, extension, options in tar_formats:
            def verify_tar(format_name=format_name, extension=extension, options=options):
                output = root / f"stream-{format_name.replace('.', '-')}{extension}"
                expect_success(
                    executable,
                    root,
                    env,
                    args.timeout,
                    "create",
                    create_args(output, [source], [*options, "--test-after"]),
                )
                check_payload(read_tar(output), source.name, payload)
                system_7z_test(seven_zip, root, env, args.timeout, output)

            run_case(
                f"{format_name} Python readback, supported threads, system test",
                verify_tar,
                failures,
            )

        def verify_non_solid():
            output = root / "independent-blocks.7z"
            expect_success(
                executable, root, env, args.timeout, "create",
                create_args(output, [solid_inputs], ["--algorithm", "lzma2",
                                                     "--dict-size", "1MiB", "--test-after"]),
            )
            system_7z_test(seven_zip, root, env, args.timeout, output)
            check_coder_properties(seven_zip, root, env, args.timeout, output, "LZMA2:20", False)

        run_case("7z independent blocks by default", verify_non_solid, failures)

        def verify_xz_dictionary():
            xz_input = solid_inputs / "alpha.bin"
            output = root / "dictionary.tar.xz"
            expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [xz_input],
                    ["--dict-size", "1MiB", "--test-after"],
                ),
            )
            check_payload(read_tar(output), xz_input.name, payload * 5)
            system_7z_test(seven_zip, root, env, args.timeout, output)
            check_coder_properties(seven_zip, root, env, args.timeout, output, "LZMA2:20", False)

        run_case("TAR.XZ dictionary size and independent readback", verify_xz_dictionary, failures)

        def verify_filters():
            inputs = root / "filter-inputs"
            (inputs / "nested").mkdir(parents=True)
            expected = {
                "keep.txt": b"synthetic text payload",
                "keep.log": b"synthetic log payload",
            }
            for name, body in expected.items():
                (inputs / name).write_bytes(body)
            (inputs / "skip.tmp").write_bytes(b"excluded extension")
            (inputs / "nested" / "hidden.txt").write_bytes(b"excluded directory")
            output = root / "filtered.zip"
            options = [
                "--include",
                "*.txt",
                "--include",
                "*.log",
                "--exclude",
                "nested",
                "--test-after",
            ]
            expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(output, [inputs], options),
            )
            entries = read_zip(output)
            actual = {Path(name).name: body for name, body in entries.items()}
            require(actual == expected, "include/exclude selection differs")
            system_7z_test(seven_zip, root, env, args.timeout, output)

        run_case("include/exclude filtering and independent ZIP readback", verify_filters, failures)

        def verify_volume(size, tag):
            output = root / f"volume-{tag}.7z"
            expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [volume_source],
                    ["--volume-size", size, "--test-after", "--threads", "2"],
                ),
            )
            parts = sorted(root.glob(output.name + ".*"))
            require(len(parts) >= 2, "volume setting did not produce multiple parts")
            require(parts[0].name.endswith(".001"), "first volume is missing")
            system_7z_test(seven_zip, root, env, args.timeout, parts[0])

        run_case("preset volume size 64KiB", lambda: verify_volume("64KiB", "preset"), failures)
        run_case("custom volume size 96KiB", lambda: verify_volume("96KiB", "custom"), failures)

        def verify_existing_output():
            output = root / "existing.zip"
            expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(output, [source], ["--test-after"]),
            )
            before = output.read_bytes()
            expect_failure(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(output, [source], ["--test-after"]),
            )
            require(output.read_bytes() == before, "existing target was modified")

        run_case("existing output is refused and preserved", verify_existing_output, failures)

        def verify_invalid_parameters():
            cases = (
                (
                    "invalid thread count",
                    root / "bad-threads.zip",
                    ["--threads", "0"],
                ),
                (
                    "non-power-of-two dictionary",
                    root / "bad-dictionary.7z",
                    ["--dict-size", "3MiB"],
                ),
                (
                    "unsupported algorithm",
                    root / "bad-algorithm.tar",
                    ["--algorithm", "lzma2"],
                ),
                (
                    "solid ZIP",
                    root / "bad-solid.zip",
                    ["--solid"],
                ),
            )
            for label, output, options in cases:
                expect_failure(
                    executable,
                    root,
                    env,
                    args.timeout,
                    "create",
                    create_args(output, [source], options),
                )
                require(not output.exists(), f"{label} created an output")

        run_case("invalid compression parameters are refused", verify_invalid_parameters, failures)

        def plan_delete(path, output):
            _, data = expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(output, [path], ["--delete-sources", "--plan"]),
            )
            token = data.get("confirm_delete")
            require(isinstance(token, str) and bool(token), "delete plan has no confirmation")
            require(path.exists(), "planning deleted the source")
            return token

        def verify_delete_confirmation():
            path = root / "delete-success.txt"
            path.write_bytes(b"synthetic delete confirmation source")
            output = root / "delete-success.zip"
            token = plan_delete(path, output)
            expect_failure(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [path],
                    ["--delete-sources", "--confirm-delete", "incorrect-confirmation"],
                ),
            )
            require(path.exists(), "bad confirmation deleted the source")
            require(not output.exists(), "bad confirmation created an archive")
            expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [path],
                    ["--delete-sources", "--confirm-delete", token, "--test-after"],
                ),
            )
            require(not path.exists(), "confirmed source was not deleted")
            check_payload(read_zip(output), path.name, b"synthetic delete confirmation source")
            system_7z_test(seven_zip, root, env, args.timeout, output)

        run_case("delete plan, wrong token refusal, and valid second confirmation", verify_delete_confirmation, failures)

        def verify_changed_source_survives():
            path = root / "delete-changed.txt"
            path.write_bytes(b"synthetic original source")
            output = root / "delete-changed.zip"
            token = plan_delete(path, output)
            changed = b"synthetic modified source after plan"
            path.write_bytes(changed)
            expect_failure(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [path],
                    ["--delete-sources", "--confirm-delete", token],
                ),
            )
            require(path.is_file(), "changed source was deleted")
            require(path.read_bytes() == changed, "changed source content was altered")
            require(not output.exists(), "changed source produced an archive")

        run_case("modified source is refused and retained", verify_changed_source_survives, failures)

        def verify_preset_and_password_stdin():
            preset_path = root / "encrypted-preset.json"
            output = root / "preset-created.7z"
            export_process, _ = expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [source],
                    [
                        "--algorithm",
                        "lzma2",
                        "--threads",
                        "2",
                        "--dict-size",
                        "1MiB",
                        "--solid",
                        "--include",
                        "*.bin",
                        "--exclude",
                        "*.tmp",
                        "--export-preset",
                        preset_path,
                        "--password-stdin",
                    ],
                ),
                input_bytes=SYNTHETIC_PASSWORD,
            )
            require(
                SYNTHETIC_PASSWORD.strip() not in export_process.stdout + export_process.stderr,
                "password appeared in export process output",
            )
            require(preset_path.is_file(), "preset was not exported")
            preset_bytes = preset_path.read_bytes()
            require(SYNTHETIC_PASSWORD.strip() not in preset_bytes, "password was stored in preset")
            preset = json.loads(preset_bytes)
            require(preset.get("encrypted") is True, "preset lost encryption intent")
            require("password" not in preset, "preset contains a password field")
            require(not output.exists(), "preset export created an archive")

            create_process, _ = expect_success(
                executable,
                root,
                env,
                args.timeout,
                "create",
                create_args(
                    output,
                    [source],
                    ["--preset", preset_path, "--password-stdin", "--test-after"],
                ),
                input_bytes=SYNTHETIC_PASSWORD,
            )
            require(
                SYNTHETIC_PASSWORD.strip() not in create_process.stdout + create_process.stderr,
                "password appeared in create process output",
            )
            require(output.is_file(), "preset archive was not created")
            expect_success(
                executable,
                root,
                env,
                args.timeout,
                "test",
                [output, "--password-stdin"],
                input_bytes=SYNTHETIC_PASSWORD,
            )
            wrong_process, _ = expect_failure(
                executable,
                root,
                env,
                args.timeout,
                "test",
                [output, "--password-stdin"],
                input_bytes=WRONG_PASSWORD,
            )
            require(
                SYNTHETIC_PASSWORD.strip() not in wrong_process.stdout + wrong_process.stderr,
                "correct password appeared in wrong-password output",
            )
            require(
                WRONG_PASSWORD.strip() not in wrong_process.stdout + wrong_process.stderr,
                "wrong password appeared in process output",
            )

        run_case("preset secret stripping and password-stdin success/failure", verify_preset_and_password_stdin, failures)

    if failures:
        print(f"{len(failures)} compression acceptance case(s) failed", flush=True)
        return 1
    print("All compression acceptance cases passed", flush=True)
    print(
        "Python zipfile decodes deflate, lzma, and bzip2. "
        "Deflate64 and PPMd are independently verified by system 7z.",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
