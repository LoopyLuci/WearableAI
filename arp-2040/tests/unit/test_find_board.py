import sys
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import find_board  # noqa: E402


def P(dev, vid, pid):
    return SimpleNamespace(device=dev, vid=vid, pid=pid)


def test_matches_only_the_nano_rp2040_connect():
    ports = [P("COM3", 0x1234, 0x5678), P("COM20", 0x2341, 0x005E), P("COM9", None, None), P("COM4", 0x2341, 0x005E)]
    assert find_board.find_ports(ports) == ["COM20", "COM4"]
    assert find_board.find_ports([]) == []


def test_github_output_reports_not_found_without_failing(tmp_path, monkeypatch):
    out = tmp_path / "out.txt"
    monkeypatch.setenv("GITHUB_OUTPUT", str(out))
    monkeypatch.setitem(sys.modules, "serial", None)  # forces ImportError: no pyserial, no board
    assert find_board.main(["--github-output"]) == 0
    assert out.read_text() == "found=false\nport=\n"
