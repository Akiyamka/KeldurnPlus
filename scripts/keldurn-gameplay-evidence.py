#!/usr/bin/env python3
"""Read-only static inspection of the pinned native Keldurn build (no credentials).

Requires the existing pefile/capstone analysis environment. Prints to stdout only;
redirect output under the project if desired. Never executes the inspected image.
"""
import argparse
import bisect
import hashlib
import json
import re
import struct

import capstone
import pefile


EXPECTED = "526525a1fda42740eec81d0854f3a4eb45e6e95e8663aa016b4110d3205821bd"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe")
    sub = parser.add_subparsers(dest="command", required=True)
    dis = sub.add_parser("disasm")
    dis.add_argument("addresses", nargs="+", type=lambda s: int(s, 0))
    span = sub.add_parser("range")
    span.add_argument("start", type=lambda s: int(s, 0))
    span.add_argument("end", type=lambda s: int(s, 0))
    refs = sub.add_parser("refs")
    refs.add_argument("strings", nargs="+")
    raw = sub.add_parser("bytes")
    raw.add_argument("address", type=lambda s: int(s, 0))
    raw.add_argument("count", type=int)
    args = parser.parse_args()
    data = open(args.exe, "rb").read()
    if hashlib.sha256(data).hexdigest() != EXPECTED:
        parser.error("image differs from pinned build 10")
    pe = pefile.PE(data=data, fast_load=True)
    pe.parse_data_directories(directories=[pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_EXCEPTION"]])
    base = pe.OPTIONAL_HEADER.ImageBase
    functions = [(base + e.struct.BeginAddress, base + e.struct.EndAddress)
                 for e in pe.DIRECTORY_ENTRY_EXCEPTION]
    starts = [f[0] for f in functions]

    def offset(address):
        return pe.get_offset_from_rva(address - base)

    def function(address):
        i = bisect.bisect_right(starts, address) - 1
        return functions[i] if i >= 0 and address < functions[i][1] else (address, address + 128)

    if args.command == "bytes":
        pos = offset(args.address)
        print(data[pos:pos + args.count].hex(" "))
        print(repr(data[pos:pos + args.count]))
    elif args.command == "refs":
        targets = {}
        for string in args.strings:
            for match in re.finditer(re.escape(string.encode()), data):
                address = base + pe.get_rva_from_offset(match.start())
                targets[address] = string
        result = {"strings": {hex(k): v for k, v in targets.items()}, "refs": []}
        pattern = rb"[\x40-\x4f]?[\x03\x0b\x23\x2b\x33\x39\x3b\x63\x8b\x8d\xff][\x05\x0d\x15\x1d\x25\x2d\x35\x3d]...."
        for section in pe.sections:
            if not section.Characteristics & 0x20000000:
                continue
            for match in re.finditer(pattern, section.get_data(), re.S):
                address = base + section.VirtualAddress + match.start()
                target = address + len(match.group()) + struct.unpack("<i", match.group()[-4:])[0]
                if target in targets:
                    result["refs"].append({"string": targets[target], "instruction": hex(address),
                                           "function": [hex(x) for x in function(address)]})
        print(json.dumps(result, indent=2))
    else:
        decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
        decoder.detail = True
        ranges = ([(args.start, args.end)] if args.command == "range"
                  else [function(address) for address in args.addresses])
        for lo, hi in ranges:
            print(f"FUNCTION {lo:#x}..{hi:#x}")
            # Decode from an unwind-table boundary, even if the requested range starts
            # in the middle of an instruction. Filtering never changes instruction alignment.
            decode_lo = function(lo)[0]
            for ins in decoder.disasm(data[offset(decode_lo):offset(hi - 1) + 1], decode_lo):
                if ins.address < lo:
                    continue
                annotations = []
                for operand in ins.operands:
                    if operand.type == capstone.x86.X86_OP_MEM and operand.mem.base == capstone.x86.X86_REG_RIP:
                        target = ins.address + ins.size + operand.mem.disp
                        try:
                            pos = offset(target)
                            literal = re.match(rb"[ -~]{4,}", data[pos:pos + 160])
                            if literal:
                                annotations.append(repr(literal[0].decode()))
                        except pefile.PEFormatError:
                            pass
                print(f"{ins.address:x}: {ins.mnemonic:8} {ins.op_str:48} {' '.join(annotations)}")


if __name__ == "__main__":
    main()
