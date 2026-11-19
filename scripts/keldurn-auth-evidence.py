#!/usr/bin/env python3
"""Inspect public auth-code constants in a pinned native EXE, without executing it.

Requires the existing research environment's pefile and capstone. The script reads
only --exe and writes JSON to stdout; it never opens saved sessions or makes requests.
"""

import argparse
import hashlib
import json
from pathlib import Path


EXPECTED_SHA256 = "526525a1fda42740eec81d0854f3a4eb45e6e95e8663aa016b4110d3205821bd"
MARKERS = (
    "/native/authorize", "/api/native/token", "/api/me", "/api/play",
    "/api/native/logout", "KeldurnSession", "session_token", "wr_session=",
    "X-Requested-With", "x-keldurn-auth-us", "Keldurn-Desktop/0.1",
    "Keldurn-Native/0.1", "refresh_token", "expires_in",
    "http-1.5.0", "tokio-tungstenite-0.29.0",
    "x-requested-with", "https://play.keldurn.com", "client_id",
    "redirect_uri", "code_challenge_method", "grant_type", "code_verifier",
)
# Instruction-aligned, bounded windows; addresses are preferred VAs, before ASLR.
WINDOWS = {
    "authorize_query_fields": (0x140024B54, 0x140024E54),
    "token_exchange_form_fields": (0x1400322B6, 0x14003257F),
    "session_cookie_validation_and_format": (0x144232E99, 0x144232F94),
    "invalid_session_http_status_policy": (0x144232141, 0x144232177),
    "replacement_cookie_application": (0x144232A22, 0x144232ACE),
    "response_auth_time_header": (0x144223DE1, 0x144223E88),
    "auth_time_numeric_metric": (0x144224074, 0x1442240AD),
    "callback_issuer_and_code_validation": (0x1400274E8, 0x140027590),
    "websocket_destination_ports": (0x14429871F, 0x144298770),
    "play_request_method_and_dispatch": (0x1442860DD, 0x144286142),
    "logout_request_method_and_dispatch": (0x144297B4D, 0x144297BAC),
    "logout_success_status": (0x144297C03, 0x144297C19),
    "account_validation_request_arguments": (0x140028587, 0x1400285C3),
    "websocket_cookie_header": (0x14423615E, 0x14423624A),
    "websocket_origin_header": (0x1442362C8, 0x1442363D6),
    "websocket_user_agent": (0x144236454, 0x1442364B4),
    "websocket_requested_with_value": (0x144236532, 0x1442365A3),
    "requested_with_header_name": (0x14423A93C, 0x14423A95F),
    "play_required_field_checks_and_defaults": (0x144288A10, 0x144288AFE),
    "play_missing_faction_mask": (0x14428931F, 0x14428936F),
    "play_missing_recommended_faction": (0x144289864, 0x1442898B4),
    "play_missing_account_faction": (0x14428A626, 0x14428A676),
    "play_missing_quest_history": (0x14428A67B, 0x14428A6D2),
    "websocket_origin_object_and_default_port": (0x1442988D4, 0x144298988),
    "https_default_port": (0x1449756D2, 0x1449756EE),
    "https_default_port_result": (0x14497572E, 0x144975738),
    "origin_string_passed_to_worker": (0x14429950B, 0x144299530),
    "native_message_variant_jump": (0x14424C4E1, 0x14424C51E),
    "native_message_variant_one_header": (0x14424C8C8, 0x14424C8EB),
}
DATA_WINDOWS = {
    # Rust's encoded fmt strings: argument, literal length/text, argument, end.
    "origin_format_without_explicit_port": (0x1457DC49A, 7),
    "origin_format_with_explicit_port": (0x1457DC490, 10),
    "message_variant_zero_frame_header": (0x144EE96F0, 8),
    "message_variant_one_frame_header": (0x144EE96E0, 8),
    "message_variant_two_frame_header": (0x144EE96D0, 8),
}


def inspect(exe):
    import capstone
    import pefile

    data = exe.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    if digest != EXPECTED_SHA256:
        raise ValueError(f"unsupported EXE SHA-256: {digest}")
    pe = pefile.PE(data=data, fast_load=True)
    base = pe.OPTIONAL_HEADER.ImageBase
    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    decoder.detail = True

    def offset(address):
        return pe.get_offset_from_rva(address - base)

    def instructions(start, end):
        result = []
        block = data[offset(start):offset(end - 1) + 1]
        for instruction in decoder.disasm(block, start):
            entry = {
                "va": hex(instruction.address),
                "mnemonic": instruction.mnemonic,
                "operands": instruction.op_str,
            }
            for operand in instruction.operands:
                if (operand.type == capstone.x86.X86_OP_MEM
                        and operand.mem.base == capstone.x86.X86_REG_RIP):
                    address = instruction.address + instruction.size + operand.mem.disp
                    try:
                        # Only a bounded preview of public static literals.
                        sample = data[offset(address):offset(address) + 80]
                    except pefile.PEFormatError:
                        continue
                    if sample and all(32 <= char < 127 for char in sample[:4]):
                        prefix = bytes(iter_prefix(sample))
                        entry["rip_literal_preview"] = prefix.decode("ascii")
            result.append(entry)
        return result

    markers = {}
    for marker in MARKERS:
        needle = marker.encode("ascii")
        positions = []
        start = 0
        while (position := data.find(needle, start)) >= 0:
            positions.append(hex(position))
            start = position + len(needle)
        markers[marker] = positions
    return {
        "exe_sha256": digest,
        "preferred_image_base": hex(base),
        "marker_file_offsets": markers,
        "instruction_windows": {
            name: instructions(*bounds) for name, bounds in WINDOWS.items()
        },
        "method_constant_first_bytes": {
            "play": data[offset(0x1456CB958)],
            "logout": data[offset(0x1456CB898)],
        },
        "standard_header_constant_first_two_qwords": {
            name: [
                int.from_bytes(data[offset(address) + shift:
                                    offset(address) + shift + 8], "little")
                for shift in (0, 8)
            ]
            for name, address in {
                "cookie": 0x145786538,
                "origin": 0x1456CAF38,
                "user_agent": 0x1457753A0,
                "set_cookie": 0x1456CB6E8,
            }.items()
        },
        "static_data_windows": {
            name: {
                "va": hex(address),
                "hex": data[offset(address):offset(address) + length].hex(" "),
            }
            for name, (address, length) in DATA_WINDOWS.items()
        },
        "native_message_jump_targets": {
            str(tag): hex(0x14586C0FC + int.from_bytes(
                data[offset(0x14586C0FC) + 4 * tag:
                     offset(0x14586C0FC) + 4 * tag + 4], "little", signed=True))
            for tag in range(6)
        },
        "limits": [
            "Static inspection only; no client execution or authenticated requests.",
            "Absence of a marker does not prove absence of equivalent behavior.",
            "Rust method discriminants require matching source/ABI interpretation.",
        ],
    }


def iter_prefix(data):
    for value in data:
        if not 32 <= value < 127:
            break
        yield value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(inspect(args.exe), indent=2))


if __name__ == "__main__":
    main()
