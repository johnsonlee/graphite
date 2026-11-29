#!/usr/bin/env bash
# Rebuild these small real files with LLVM's cross assemblers and linkers.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
: "${CLANG:=clang}" "${ELF_LD:=ld.lld}" "${MACH_LD:=ld64.lld}" "${LIPO:=llvm-lipo}" "${DSYMUTIL:=dsymutil}"
cat >"$work/caller.s" <<'ASM'
.text
.globl checkout
checkout:
 .space 16
 .quad pay
.bss
 .space 64
ASM
echo 'int pay(void) { return 3; }' > "$work/pay.c"
echo 'extern int pay(void); int checkout(void) { return pay(); }' > "$work/cart.c"
"$CLANG" -target x86_64-linux-gnu -c "$work/caller.s" -o checkout-elf.bin
"$CLANG" -target x86_64-linux-gnu -fPIC -c "$work/pay.c" -o "$work/pay.o"
"$CLANG" -target x86_64-linux-gnu -fPIC -c "$work/cart.c" -o "$work/cart.o"
"$ELF_LD" -shared -soname libpay.so "$work/pay.o" -o "$work/libpay.so"
"$ELF_LD" -shared "$work/cart.o" "$work/libpay.so" -o "$work/cart.so"
python3 - "$work/cart.so" <<'PY'
# Drop the section-header inventory; loader headers and the exact DT_NEEDED table remain.
import pathlib, sys
data = bytearray(pathlib.Path(sys.argv[1]).read_bytes())
assert data[:6] == b'\x7fELF\x02\x01'
data[40:48] = bytes(8)
data[60:64] = bytes(4)
pathlib.Path("sectionless-elf.bin").write_bytes(data)
PY
for cpu in arm64 x86_64; do
    "$CLANG" -target "$cpu-apple-macos11" -g -fdebug-prefix-map="$work"=/fixture -c "$work/pay.c" -o "$work/$cpu-pay.o"
    "$CLANG" -target "$cpu-apple-macos11" -c "$work/cart.c" -o "$work/$cpu-cart.o"
    "$MACH_LD" -dylib -arch "$cpu" -platform_version macos 11.0 11.0 -install_name '@rpath/Pay.framework/Pay' "$work/$cpu-pay.o" -o "$work/Pay-$cpu"
    "$MACH_LD" -dylib -arch "$cpu" -platform_version macos 11.0 11.0 -install_name '@rpath/Cart' -rpath '@loader_path/Frameworks' -undefined dynamic_lookup "$work/$cpu-cart.o" "$work/Pay-$cpu" -o "$work/Cart-$cpu"
done
"$LIPO" -create "$work/Cart-arm64" "$work/Cart-x86_64" -output checkout-fat-macho.bin
cp "$work/Pay-arm64" pay-arm64-macho.bin
"$DSYMUTIL" --flat "$work/Pay-arm64" -o pay-dsym.bin
chmod 644 *.bin
