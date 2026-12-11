"""Build bin/phonekey-server.jar (a dex jar run on the phone with app_process).

Needs only a JDK (javac/java on PATH or JAVA_HOME). The first run downloads two
build tools into server/.cache:
  - android.jar API stubs (Maven Central, com.google.android:android:4.1.1.4)
  - D8 dexer (Google Maven, com.android.tools:r8)

Usage:  python server/build.py
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import time
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
SRC = HERE / "src"
STUBS = HERE / "stubs"
CACHE = HERE / ".cache"
BUILD = HERE / "build"
OUTPUT = HERE.parent / "bin" / "phonekey-server.jar"

R8_VERSION = "8.13.24"
DOWNLOADS = {
    "android.jar": "https://repo1.maven.org/maven2/com/google/android/android/4.1.1.4/android-4.1.1.4.jar",
    "r8.jar": f"https://dl.google.com/android/maven2/com/android/tools/r8/{R8_VERSION}/r8-{R8_VERSION}.jar",
}


def tool(name: str) -> str:
    exe = name + (".exe" if os.name == "nt" else "")
    java_home = os.environ.get("JAVA_HOME")
    if java_home and (Path(java_home) / "bin" / exe).exists():
        return str(Path(java_home) / "bin" / exe)
    found = shutil.which(name)
    if not found:
        sys.exit(f"error: '{name}' not found. Install a JDK (17+) and put it on PATH or set JAVA_HOME.")
    return found


def fetch(name: str) -> Path:
    path = CACHE / name
    if path.exists():
        return path
    CACHE.mkdir(parents=True, exist_ok=True)
    url = DOWNLOADS[name]
    print(f"downloading {url}")
    tmp = path.with_suffix(".part")
    with urllib.request.urlopen(url, timeout=120) as resp, open(tmp, "wb") as f:
        shutil.copyfileobj(resp, f)
    tmp.replace(path)
    return path


def main() -> None:
    javac = tool("javac")
    java = tool("java")
    android_jar = fetch("android.jar")
    r8_jar = fetch("r8.jar")

    classes = BUILD / "classes"
    stub_classes = BUILD / "stubs"
    if BUILD.exists():
        shutil.rmtree(BUILD)
    classes.mkdir(parents=True)
    stub_classes.mkdir(parents=True)

    # Hidden framework types we compile against; they exist on the phone, so they stay out of the dex.
    stubs = sorted(str(p) for p in STUBS.rglob("*.java"))
    if stubs:
        subprocess.run(
            [javac, "--release", "8", "-encoding", "UTF-8",
             "-classpath", str(android_jar), "-d", str(stub_classes), *stubs],
            check=True,
        )

    sources = sorted(str(p) for p in SRC.rglob("*.java"))
    print(f"javac: {len(sources)} files")
    subprocess.run(
        [javac, "--release", "8", "-encoding", "UTF-8",
         "-classpath", os.pathsep.join([str(android_jar), str(stub_classes)]), "-d", str(classes), *sources],
        check=True,
    )
    stub_jar = BUILD / "stubs.jar"
    with zipfile.ZipFile(stub_jar, "w") as z:
        for f in stub_classes.rglob("*.class"):
            z.write(f, f.relative_to(stub_classes).as_posix())

    class_files = sorted(str(p) for p in classes.rglob("*.class"))
    # D8 writes into the build folder, never straight into bin\: cargo embeds bin\phonekey-server.jar
    # (include_bytes! in pk-base), and on 2026-11-28 a cargo build failed because it read the jar while the old
    # build.py had deleted it and D8 was still writing it. The finished jar is put in place atomically below.
    built = BUILD / "phonekey-server.jar"
    print(f"d8: {len(class_files)} classes -> {built}")
    subprocess.run(
        [java, "-cp", str(r8_jar), "com.android.tools.r8.D8", "--release", "--min-api", "21",
         "--lib", str(android_jar), "--lib", str(Path(java).resolve().parent.parent),
         "--classpath", str(stub_jar), "--output", str(built), *class_files],
        check=True,
    )
    # resources next to classes.dex (none ship today); the server reads them from its own jar
    res = HERE / "res"
    if res.is_dir():
        with zipfile.ZipFile(built, "a", zipfile.ZIP_DEFLATED) as z:
            for f in sorted(res.iterdir()):
                if f.is_file():
                    z.write(f, "res/" + f.name)
                    print(f"resource: res/{f.name}")
    install(built, OUTPUT)


def install(built: Path, output: Path) -> None:
    """Put the jar at `output` so that a reader sees either the old file or the new one, never a partial one:
    copy it next to the target (same folder = same volume) and rename it over the target (os.replace, which is
    MoveFileEx(REPLACE_EXISTING) on Windows). An identical jar is left alone so cargo does not rebuild for nothing."""
    data = built.read_bytes()
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists() and output.read_bytes() == data:
        print(f"ok: {output} unchanged ({len(data)} bytes)")
        return
    tmp = output.with_name(f".{output.name}.{os.getpid()}.tmp")
    with open(tmp, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    # A reader that opened the old jar without FILE_SHARE_DELETE makes the rename fail on Windows for a moment;
    # retry for up to ~5 s instead of failing the build.
    for attempt in range(50):
        try:
            os.replace(tmp, output)
            break
        except PermissionError:
            if attempt == 49:
                tmp.unlink(missing_ok=True)
                raise
            time.sleep(0.1)
    print(f"ok: {output} ({len(data)} bytes)")


if __name__ == "__main__":
    main()
