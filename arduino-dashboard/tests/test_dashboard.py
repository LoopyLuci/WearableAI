"""
Tests for Arduino Dashboard Backend, Transport, TinyML, and Log Reader
"""
import pytest
import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent.parent / "host-tools"))

# Test basic imports
def test_imports():
    """Verify all modules can be imported"""
    from transport.serial_transport import SerialTransport
    from transport.ble_transport import BLETransport, BLETransportBridge, ble_bridge
    from transport.wifi_transport import WiFiTransport
    from tools import compile_sketch, flash_firmware, build_and_flash, call_tool, TOOLS
    assert SerialTransport is not None
    assert BLETransport is not None
    assert WiFiTransport is not None
    assert len(TOOLS) > 0

# Test transport classes
def test_serial_transport_init():
    from transport.serial_transport import SerialTransport
    t = SerialTransport(port="COM15", baudrate=921600)
    assert t.port == "COM15"
    assert t.baudrate == 921600
    assert t.serial is None

def test_ble_transport_init():
    from transport.ble_transport import BLETransport, BLETransportBridge, ble_bridge
    t = BLETransport(device_name="ARP-2040")
    assert t.device_name == "ARP-2040"
    assert t._connected is False
    assert ble_bridge is not None

def test_wifi_transport_init():
    from transport.wifi_transport import WiFiTransport
    t = WiFiTransport(host="192.168.4.1", port=8080)
    assert t.host == "192.168.4.1"
    assert t.port == 8080
    assert t.base_url == "http://192.168.4.1:8080"

# Test tools registry
def test_tools_registry():
    from tools import TOOLS, call_tool
    assert "compile" in TOOLS
    assert "flash" in TOOLS
    assert "build_and_flash" in TOOLS

# Test backend imports
def test_backend_import():
    """Test backend main module can be imported without error"""
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main
    assert main.app is not None
    assert main.state is not None
    assert all(middleware.cls.__name__ != "CORSMiddleware" for middleware in main.app.user_middleware)

def test_dashboard_defaults_to_loopback():
    """Keep the unauthenticated dashboard local by default."""
    import inspect
    sys.path.insert(0, str(Path(__file__).parent.parent / "scripts"))
    from build_runner import start_dashboard
    assert inspect.signature(start_dashboard).parameters["host"].default == "127.0.0.1"

def test_dashboard_rejects_untrusted_host_and_cross_origin_actions():
    from fastapi.testclient import TestClient
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main

    client = TestClient(main.app, base_url="http://localhost", headers={"Authorization": f"Bearer {main.DASHBOARD_TOKEN}"})
    assert client.get("/api/health", headers={"host": "attacker.example"}).status_code == 400
    for origin in ("http://attacker.example", "http://localhost:3000", "null"):
        response = client.post(
            "/api/connect/serial",
            headers={"origin": origin},
        )
        assert response.status_code == 403
    same_origin = client.post(
        "/api/models/validate",
        headers={"origin": "http://localhost"},
    )
    assert same_origin.status_code == 422

def test_dashboard_websocket_rejects_cross_origin_and_allows_same_origin():
    from fastapi.testclient import TestClient
    from starlette.websockets import WebSocketDisconnect
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main

    client = TestClient(main.app, base_url="http://localhost")
    token = main.DASHBOARD_TOKEN
    with pytest.raises(WebSocketDisconnect) as error:
        with client.websocket_connect(
            f"/ws?token={token}",
            headers={"origin": "http://attacker.example", "host": "localhost"},
        ):
            pass
    assert error.value.code == 1008

    with client.websocket_connect(
        f"/ws?token={token}",
        headers={"origin": "http://localhost", "host": "localhost"},
    ) as websocket:
        assert websocket.receive_json()["type"] == "connection"

def test_dashboard_requires_the_access_token_on_api_and_websocket():
    from fastapi.testclient import TestClient
    from starlette.websockets import WebSocketDisconnect
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main

    client = TestClient(main.app, base_url="http://localhost")
    token = main.DASHBOARD_TOKEN
    assert len(token) >= 32
    assert client.get("/api/health").status_code == 401
    assert client.get("/api/health", headers={"Authorization": "Bearer wrong"}).status_code == 401
    assert client.get("/api/health", headers={"Authorization": f"Bearer {token}"}).status_code == 200
    assert client.get("/api/health", headers={"X-Dashboard-Token": token}).status_code == 200
    assert client.post("/api/disconnect").status_code == 401
    for url in ("/ws", "/ws?token=wrong"):
        with pytest.raises(WebSocketDisconnect) as error:
            with client.websocket_connect(url, headers={"host": "localhost"}):
                pass
        assert error.value.code == 1008
    # The page itself is served without a token and carries it for its own script.
    page = client.get("/")
    assert page.status_code == 200
    assert f'name="dashboard-token" content="{token}"' in page.text
    assert page.headers["cache-control"] == "no-store"


def test_token_is_created_once_in_the_data_folder_and_reused(tmp_path, monkeypatch):
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main

    monkeypatch.setenv("ARP2040_DASHBOARD_DATA", str(tmp_path / "data"))
    first = main.load_or_create_token()
    assert (tmp_path / "data" / "dashboard-token").read_text().strip() == first
    assert main.load_or_create_token() == first
    (tmp_path / "data" / "dashboard-token").write_text("short")
    assert main.load_or_create_token() != "short"


# Test TinyML pipeline
def test_tinyml_import():
    """Test TinyML pipeline module can be imported"""
    sys.path.insert(0, str(Path(__file__).parent.parent / "host-tools"))
    from tinyml import TinyMLPipeline, pipeline, list_models, get_model_details, generate_dummy_model, train_model, validate_model, package_model, deploy_model, get_model_status, delete_model
    assert pipeline is not None
    assert len(pipeline.models_dir.name) > 0

@pytest.mark.asyncio
async def test_tinyml_generate_dummy():
    """Test generating a dummy model"""
    from tinyml import generate_dummy_model
    result = await generate_dummy_model("kws_cnn", overwrite=True)
    assert result["ok"] is True
    assert result["model"] == "kws_cnn"
    assert Path(result["path"]).exists()

@pytest.mark.asyncio
async def test_tinyml_train_dummy():
    """Test simulated training"""
    from tinyml import train_model
    result = await train_model("kws_cnn", epochs=1)
    assert result["ok"] is True
    assert "training" in result
    assert result["training"]["status"] == "completed"

@pytest.mark.asyncio
async def test_tinyml_validate():
    """Test model validation"""
    from tinyml import validate_model
    result = await validate_model("nonexistent.tflite")
    assert result["ok"] is False

@pytest.mark.asyncio
async def test_tinyml_package():
    """Test model packaging"""
    from tinyml import generate_dummy_model, package_model
    gen = await generate_dummy_model("kws_cnn", overwrite=True)
    assert gen["ok"] is True
    pkg = await package_model(gen["path"])
    assert pkg["ok"] is True
    assert pkg["format"] == "armodel"
    assert Path(pkg["output"]).exists()

@pytest.mark.asyncio
async def test_tinyml_deploy():
    """Test model deployment"""
    from tinyml import generate_dummy_model, deploy_model
    gen = await generate_dummy_model("kws_cnn", overwrite=True)
    assert gen["ok"] is True
    dep = await deploy_model("kws_cnn")
    assert dep["ok"] is True
    assert dep["target"] == "device"

@pytest.mark.asyncio
async def test_tinyml_list_and_status():
    """Test listing models and status"""
    from tinyml import list_models, get_model_status
    listing = await list_models()
    assert "models" in listing
    assert "available_specs" in listing
    
    status = await get_model_status()
    assert "models_dir" in status
    assert "models" in status
    assert status["count"] >= 0

# Test transport classes
def test_serial_transport_init():
    from transport.serial_transport import SerialTransport
    t = SerialTransport(port="COM15", baudrate=921600)
    assert t.port == "COM15"
    assert t.baudrate == 921600
    assert t.serial is None

def test_ble_transport_init():
    from transport.ble_transport import BLETransport, BLETransportBridge, ble_bridge
    t = BLETransport(device_name="ARP-2040")
    assert t.device_name == "ARP-2040"
    assert t._connected is False
    assert ble_bridge is not None

def test_wifi_transport_init():
    from transport.wifi_transport import WiFiTransport
    t = WiFiTransport(host="192.168.4.1", port=8080)
    assert t.host == "192.168.4.1"
    assert t.port == 8080
    assert t.base_url == "http://192.168.4.1:8080"

# Test tools registry
def test_tools_registry():
    from tools import TOOLS, call_tool
    assert "compile" in TOOLS
    assert "flash" in TOOLS
    assert "build_and_flash" in TOOLS

# Test backend imports
def test_backend_import():
    """Test backend main module can be imported without error"""
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main
    assert main.app is not None
    assert main.state is not None

# Test log reader
def test_log_reader_import():
    from log_reader import read_boot_log, tail_live_log
    assert read_boot_log is not None
    assert tail_live_log is not None

# Test async serial transport (no real hardware)
@pytest.mark.asyncio
async def test_serial_list_ports():
    from transport.serial_transport import SerialTransport
    ports = await SerialTransport.list_ports()
    assert isinstance(ports, list)

def test_tinyml_artifacts_stay_out_of_the_repository():
    """Generated test models must not overwrite committed artifacts in arp-2040/models."""
    sys.path.insert(0, str(Path(__file__).parent.parent / "host-tools"))
    from tinyml import pipeline
    repo_models = (Path(__file__).parent.parent.parent / "arp-2040" / "models").resolve()
    assert pipeline.models_dir.resolve() != repo_models
    assert repo_models not in pipeline.models_dir.resolve().parents


# ===== Firmware 0.4.x protocol (arp2040-jsonl v1 + command channel) =====

CAPS = ('{"type":"capabilities","protocol":"arp2040-jsonl","version":1,"device":"nano_rp2040_connect",'
        '"imu":"LSM6DSOX","sample_rate_hz":20,"sensor_rate_hz":104,"accel_unit":"g","gyro_unit":"dps",'
        '"audio":false,"init_error":null,"commands":1}')
IMU = '{"type":"imu","seq":5,"timestamp_ms":1200,"accel_g":[0.01,-0.02,0.98],"gyro_dps":[0.1,0.2,-0.3]}'


def test_arp_jsonl_parses_capabilities_and_imu():
    from arp_jsonl import parse_device_line, supports_commands
    caps = parse_device_line(CAPS + "\r\n")
    assert caps["device"] == "nano_rp2040_connect" and supports_commands(caps)
    imu = parse_device_line(IMU)
    assert imu["seq"] == 5 and imu["accel_g"][2] == 0.98


def test_arp_jsonl_rejects_bad_records_and_ignores_legacy():
    from arp_jsonl import parse_device_line, ProtocolError
    assert parse_device_line("[HEARTBEAT] Uptime: 3 s") is None
    assert parse_device_line("{not json") is None
    with pytest.raises(ProtocolError):
        parse_device_line('{"type":"imu","seq":1,"timestamp_ms":1,"accel_g":[9,0,0],"gyro_dps":[0,0,0]}')
    with pytest.raises(ProtocolError):
        parse_device_line(CAPS.replace('"version":1', '"version":2'))
    with pytest.raises(ProtocolError):
        parse_device_line('{"type":"x","pad":"' + "a" * 1100 + '"}')


def test_arp_jsonl_command_framing():
    import json
    from arp_jsonl import build_command, ProtocolError
    line = build_command("status", 7)
    assert line.endswith("\n") and len(line) <= 512
    assert json.loads(line) == {"v": 1, "id": 7, "op": "status"}
    for bad_op in ("set_stream", "cal_set", "unpair", ""):
        with pytest.raises(ProtocolError):
            build_command(bad_op, 1)
    for bad_id in (0, 2**31, True):
        with pytest.raises(ProtocolError):
            build_command("ping", bad_id)


def _run_lines(lines):
    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main
    main.state.telemetry_log.clear()
    main.state.info_requested = False

    async def go():
        for ln in lines:
            await main._parse_telemetry_line(ln)

    asyncio.run(go())
    return main, [(p.type, p.data) for p in main.state.telemetry_log]


def test_backend_parses_jsonl_and_keeps_legacy_fallback():
    info = ('{"type":"resp","id":1,"op":"info","ok":true,"result":{"firmware":{"version":"0.4.0"}}}')
    main, pts = _run_lines([CAPS, IMU, info, "[HEARTBEAT] Uptime: 12 s", "[INFO] hello"])
    kinds = [k for k, _ in pts]
    assert kinds == ["capabilities", "imu", "resp", "heartbeat", "log"]
    assert main.state.connection.firmware_version == "0.4.0"
    assert main.state.connection.board_type == "nano_rp2040_connect"
    assert dict(pts)["heartbeat"]["uptime_s"] == 12


def test_backend_flags_invalid_jsonl_record():
    _, pts = _run_lines(['{"type":"imu","seq":1,"timestamp_ms":1,"accel_g":[1,2],"gyro_dps":[0,0,0]}'])
    assert pts[0][0] == "protocol_error"


def test_backend_requests_info_once_when_commands_advertised():
    sent = []

    class FakeTransport:
        async def send_cmd(self, op):
            sent.append(op)
            return 1

    sys.path.insert(0, str(Path(__file__).parent.parent / "backend"))
    import main
    main.state.transport = FakeTransport()
    try:
        _run_lines([CAPS, CAPS])
        assert sent == ["info"]
    finally:
        main.state.transport = None
