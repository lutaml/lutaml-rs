#!/usr/bin/env python3
"""Build the native extension and run the Python binding tests locally.

This mirrors what ``maturin develop`` / a wheel install does, without requiring
a virtual environment: build the cdylib with Cargo, place it under
``python/lutaml`` with the interpreter's extension suffix, then run pytest with
``PYTHONPATH=python``.
"""
import os
import pathlib
import shutil
import subprocess
import sys
import sysconfig

HERE = pathlib.Path(__file__).resolve().parent


def library_name() -> str:
    if sys.platform == "darwin":
        return "lib_lutaml_native.dylib"
    if os.name == "nt":
        return "_lutaml_native.dll"
    return "lib_lutaml_native.so"


def main() -> int:
    target_dir = pathlib.Path(
        os.environ.get("CARGO_TARGET_DIR", HERE / "target")
    )
    subprocess.run(
        ["cargo", "build", *sys.argv[1:]],
        cwd=HERE,
        check=True,
        env=os.environ.copy(),
    )
    built = target_dir / "debug" / library_name()
    if not built.exists():
        print(f"built extension not found at {built}", file=sys.stderr)
        return 1
    suffix = sysconfig.get_config_var("EXT_SUFFIX") or ".so"
    destination = HERE / "python" / "lutaml" / f"_lutaml_native{suffix}"
    shutil.copy2(built, destination)
    env = os.environ.copy()
    env["PYTHONPATH"] = os.pathsep.join(
        [str(HERE / "python"), env.get("PYTHONPATH", "")]
    ).rstrip(os.pathsep)
    # Keep third-party pytest plugins installed on the host from breaking
    # collection; the binding tests need only pytest itself.
    env.setdefault("PYTEST_DISABLE_PLUGIN_AUTOLOAD", "1")
    try:
        return subprocess.run(
            [sys.executable, "-m", "pytest", str(HERE / "tests"), "-q"],
            cwd=HERE,
            env=env,
        ).returncode
    finally:
        destination.unlink(missing_ok=True)


if __name__ == "__main__":
    raise SystemExit(main())
