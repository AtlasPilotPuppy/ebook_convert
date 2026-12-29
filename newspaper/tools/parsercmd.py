"""Run a parser given as a command line, in the way PARITY.md describes. Used by score.py and reference.py."""
import json
import os
import pathlib
import shlex
import signal
import subprocess
import sys
import tempfile

TIMEOUT = 1800  # seconds for one issue
PYTHON = shlex.join([sys.executable, "-I", str(pathlib.Path(__file__).resolve().parent / "pyparser.py")])


class Failed(Exception):
    """The command did not produce a parse. .stderr may quote the paper."""

    def __init__(self, why, stderr=""):
        super().__init__(why)
        self.stderr = stderr


def execute(args, timeout=TIMEOUT):
    """-> (exit code, stdout, stderr). On a timeout or an interrupt the command and its children are killed."""
    try:
        proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                start_new_session=True)
    except OSError as e:
        raise Failed(f"cannot run {args[0]}: {e.strerror}") from None
    try:
        out, err = proc.communicate(timeout=timeout)
    except BaseException as e:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.communicate()
        if isinstance(e, subprocess.TimeoutExpired):
            raise Failed(f"no result after {timeout} s") from None
        raise
    return proc.returncode, out, err.decode("utf-8", "replace")


def command(cmd, pdf, profile, out, pages=None, tier="none", dump=None):
    """The argument list for one issue."""
    args = shlex.split(cmd) + [str(pdf), "--profile", str(profile), "-o", str(out)]
    if pages:
        args += ["--pages", ",".join(map(str, pages))]
    if tier != "none":
        args += ["--model", tier]
    if dump:
        args += ["--dump", str(dump)]
    return args


def parse(cmd, pdf, profile, pages=None, tier="none", timeout=TIMEOUT):
    """-> the parse of TRUTH_FORMAT.md, from the file the command writes, or else from what it prints."""
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "parse.json")
        code, printed, err = execute(command(cmd, pdf, profile, out, pages, tier), timeout)
        if code:
            raise Failed(f"exit {code}", err)
        try:
            if os.path.exists(out):
                with open(out, "rb") as f:
                    printed = f.read()
            data = json.loads(printed)
            if not isinstance(data["pages"], list) or not isinstance(data["articles"], list):
                raise ValueError
        except (ValueError, KeyError, TypeError, OSError, RecursionError):
            raise Failed("the output is not a parse", err) from None
    return data
