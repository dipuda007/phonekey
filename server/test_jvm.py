"""Runs the desktop tests of the phone helper's Java parts: TimingTest (MoveGate + TouchPacer),
EvenFilterTest (even turns: EvenFilter, and a model of Injector's use of it driven by TouchPacer) and DisplayBoostTest
(the fast display against a fake phone).

    python server/test_jvm.py        (needs a JDK: javac and java on PATH or JAVA_HOME)

Exit code 0 when every check passed.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = HERE / "src" / "com" / "phonekey" / "server"
TEST = HERE / "test" / "com" / "phonekey" / "server"


def tool(name: str) -> str:
    exe = name + (".exe" if os.name == "nt" else "")
    home = os.environ.get("JAVA_HOME")
    if home and (Path(home) / "bin" / exe).exists():
        return str(Path(home) / "bin" / exe)
    found = shutil.which(name)
    if not found:
        sys.exit(f"no {name}: install a JDK")
    return found


def run(sources: list[Path], main: str, classpath: list[Path] | None = None) -> bool:
    with tempfile.TemporaryDirectory() as out:
        cp = os.pathsep.join([out, *map(str, classpath or [])])
        b = subprocess.run([tool("javac"), "-encoding", "UTF-8", "-cp", cp, "-d", out, *map(str, sources)],
                           capture_output=True, text=True)
        if b.returncode:
            print(b.stdout + b.stderr)
            return False
        r = subprocess.run([tool("java"), "-cp", cp, main], capture_output=True, text=True, timeout=300)
        print(r.stdout.strip() + r.stderr.strip())
        return r.returncode == 0


if __name__ == "__main__":
    ok = run([SRC / "MoveGate.java", SRC / "TouchPacer.java", TEST / "TimingTest.java"], "com.phonekey.server.TimingTest")
    ok &= run([SRC / "EvenFilter.java", SRC / "MoveGate.java", SRC / "TouchPacer.java", TEST / "EvenFilterTest.java"],
              "com.phonekey.server.EvenFilterTest")
    # v29: DisplayBoost calls SettingsShell (android.os types: compiled against the android.jar stubs, never called here)
    android_jar = HERE / ".cache" / "android.jar"
    if not android_jar.exists():
        sys.path.insert(0, str(HERE))
        import build  # noqa: E402
        android_jar = build.fetch("android.jar")
    ok &= run([SRC / "DisplayBoost.java", SRC / "SettingsShell.java", SRC / "Ln.java", TEST / "DisplayBoostTest.java"],
              "com.phonekey.server.DisplayBoostTest", [android_jar])
    ok &= run([SRC / "UhidTouch.java", SRC / "VirtualTouch.java", SRC / "Ln.java", TEST / "UhidTouchTest.java"], "com.phonekey.server.UhidTouchTest")
    ok &= run([SRC / "UinputTouch.java", SRC / "UhidTouch.java", SRC / "VirtualTouch.java", SRC / "Ln.java", TEST / "UinputTouchTest.java"],
              "com.phonekey.server.UinputTouchTest")
    ok &= run([SRC / "InputWindows.java", TEST / "InputWindowsTest.java"], "com.phonekey.server.InputWindowsTest")
    # v28: frame statistics, HUD model, phone health, auto buffer. The android.jar stubs (build.py downloads them)
    # only let BinderDump / FrameSampler / PhoneHealth compile; the tested code never calls into Android.
    ok &= run([SRC / n for n in ("FrameStats.java", "FrameSampler.java", "BinderDump.java", "HudModel.java",
                                 "PhoneHealth.java", "TouchPacer.java", "Ln.java")] + [TEST / "V28Test.java"],
              "com.phonekey.server.V28Test", [android_jar])
    # v29: rotation re-check gate, late accounting, uinput encoder, faster display check
    ok &= run([SRC / n for n in ("RecheckGate.java", "TouchPacer.java", "UinputTouch.java", "UhidTouch.java",
                                 "VirtualTouch.java", "DisplayBoost.java", "SettingsShell.java", "Ln.java")]
              + [TEST / "V29Test.java"], "com.phonekey.server.V29Test", [android_jar])
    # the key hints (KeymapModel)
    ok &= run([SRC / "KeymapModel.java", TEST / "V30Test.java"], "com.phonekey.server.V30Test")
    sys.exit(0 if ok else 1)
