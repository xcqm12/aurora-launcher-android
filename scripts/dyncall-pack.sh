#!/usr/bin/env bash
# 为 bionic 交叉编译 dyncall 的三颗静态库，喂给 LWJGL 3.2.x / 3.1.6 那一代的 liblwjgl.so。
#
# 为什么要有这一步：3.2.2 及以前的 core 用的是 dyncall（3.3 起换成 libffi），生成绑定
# modules/lwjgl/core/src/generated/c/org_lwjgl_system_dyncall_*.c 直接调 dc*/dcb*/dl* 共 61 个入口。
# LWJGL 树里只 vendored 了 dyncall 的头（modules/lwjgl/core/src/main/c/dyncall/，BSD-2 授权文本在
# modules/lwjgl/core/dyncall_license.txt），实现一颗没有，所以这三颗 .a 必须自己编。
#
# 取哪个源：LWJGL 自家的 fork github.com/LWJGL-CI/dyncall。它按 ABI 开了分支
# master-android-arm64-v8a / master-android-armeabi-v7a，但分支只是给当时的 CI 加了一层
# travis 配方，源码停在上游 rev 241——那一版 dynload 里根本没有 dlGetLibraryPath，而 3.2.2
# vendored 的 dynload.h 第 49 行就声明了它，编出来链接期必缺。所以用 fork 的 master
# （rev 281，2020-11-22 的 3bcebd5），它既有 dlGetLibraryPath 的 unix 实现，也认 __ANDROID__。
# 工具链不抄 fork 里的 android.toolchain.cmake（那是 NDK r13b 时代的、靠环境变量拼 gcc 路径），
# 改用 NDK 自带的 build/cmake/android.toolchain.cmake。
#
# 三处源码改动（其余原样，每颗文件都留 .orig）：
#   1) 注释掉顶层 CMakeLists 的 add_subdirectory(test) 和 add_subdirectory(doc/manual)。
#      test 里 dynload_plain 的 CMakeLists 用 exec_program 跑一段
#      `ldd \`which ls\` | ...` 去猜 libc 路径，Windows 宿主上拿到的是带换行的报错文本，直接灌进
#      CMAKE_C_FLAGS 之后 build.ninja 就语法错；这两目录本来就挂着 EXCLUDE_FROM_ALL，不参与三颗库。
#   2) arm32 汇编里 `%rN` 改成 `rN`（见下方注释）。
#   3) 不抄 fork 里那份 android.toolchain.cmake，改用 NDK 自带的（NDK 30 里已经没有
#      toolchains/<triple>-4.9 那种 gcc 目录了）。
#
# 回调页的分配走 dyncallback/dyncall_alloc_wx_mmap.c：先 mmap PROT_READ|PROT_WRITE，再
# mprotect 成 PROT_READ|PROT_EXEC，不做一次性 RWX——bionic 上 W^X 是硬要求，这条能过。
#
# 用法：
#   NDK=/path/to/ndk bash scripts/dyncall-pack.sh [输出目录]
# 环境变量：
#   NDK             NDK 根目录，需含 build/cmake/android.toolchain.cmake
#   DYNCALL_PACK_WORK  下载/解包目录（默认 /tmp/dyncall-pack）
#   LWJGL_CORE_SRC  LWJGL core 模块目录（…/modules/lwjgl/core）；给了就按它的生成码现数
#                   需要哪些 dyncall 入口，没给就退回本脚本头部列的名单
#   CMAKE / NINJA   不给就按常见位置找。注意 CMake 4.x 能编（脚本已经带
#                   -DCMAKE_POLICY_VERSION_MINIMUM=3.5），Android SDK 自带的 3.22.1 也行
#   JOBS            并行数，默认 nproc
set -euo pipefail

# Git Bash 里 tar 会把 `C:/x` 的 `C:` 当成远端主机名（"Cannot connect to C: resolve failed"），
# 而调用方常从 Windows 侧传路径过来，所以进门先归一成 POSIX 写法。
topath() {
    if command -v cygpath >/dev/null 2>&1; then cygpath -u "$1"; else printf '%s\n' "$1"; fi
}

OUT="$(topath "${1:-$(pwd)/dyncall-out}")"
WORK="$(topath "${DYNCALL_PACK_WORK:-/tmp/dyncall-pack}")"
REV=3bcebd526fe16f0aa520e32597ff3dbfbf30b1e4
TARBALL="https://codeload.github.com/LWJGL-CI/dyncall/tar.gz/$REV"
TREE="$WORK/dyncall-$REV"
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 8)}"
# 2027-01-02 实测这颗 tarball 的指纹；换 rev 必须同步改这里，不然缓存下来的源是谁都不清楚。
TARBALL_SHA256=5ac91f490383557c9809da978ca2909754271ab03a977b2acad353c07063952a

: "${NDK:?需要先 export NDK=<ndk 根目录>}"
CMAKE="${CMAKE:-cmake}"
command -v "$CMAKE" >/dev/null 2>&1 || {
    for c in "/c/Program Files/CMake/bin/cmake.exe" \
             "$HOME/AppData/Local/Android/Sdk/cmake/3.22.1/bin/cmake.exe"; do
        [ -x "$c" ] && CMAKE="$c" && break
    done
}
[ -x "$CMAKE" ] || command -v "$CMAKE" >/dev/null 2>&1 || { echo "找不到 cmake，请设 CMAKE=<cmake 路径>" >&2; exit 1; }
NINJA="${NINJA:-}"
if [ -z "$NINJA" ]; then
    for n in "$HOME/AppData/Local/Android/Sdk/cmake/3.22.1/bin/ninja.exe" \
             "$HOME/AppData/Local/Android/Sdk/cmake/3.22.1/bin/ninja" ninja; do
        command -v "$n" >/dev/null 2>&1 && { NINJA="$n"; break; }
    done
fi
[ -n "$NINJA" ] || { echo "找不到 ninja，请设 NINJA=<ninja 路径>" >&2; exit 1; }

BIN="$NDK/toolchains/llvm/prebuilt/$(uname -s | grep -qi mingw && echo windows-x86_64 || echo linux-x86_64)/bin"
NM="$BIN/llvm-nm.exe"; [ -x "$NM" ] || NM="$BIN/llvm-nm"
READELF="$BIN/llvm-readelf.exe"; [ -x "$READELF" ] || READELF="$BIN/llvm-readelf"
TOOLCHAIN="$NDK/build/cmake/android.toolchain.cmake"
[ -f "$TOOLCHAIN" ] || { echo "NDK 里没有 $TOOLCHAIN" >&2; exit 1; }

if [ ! -d "$TREE" ]; then
    mkdir -p "$WORK"
    curl -fL --retry 3 -o "$WORK/dyncall.tar.gz" "$TARBALL"
    echo "$TARBALL_SHA256  $WORK/dyncall.tar.gz" | sha256sum -c -
    # 只解这一个包到自己的目录；上游代码当不可信数据处理，不 import 不 source。
    tar -xzf "$WORK/dyncall.tar.gz" -C "$WORK"
fi
[ -f "$TREE/CMakeLists.txt.orig" ] || cp "$TREE/CMakeLists.txt" "$TREE/CMakeLists.txt.orig"
sed 's|^add_subdirectory(test EXCLUDE_FROM_ALL)$|#&|; s|^add_subdirectory(doc/manual EXCLUDE_FROM_ALL)$|#&|' \
    "$TREE/CMakeLists.txt.orig" > "$TREE/CMakeLists.txt"
grep -q '^#add_subdirectory(test' "$TREE/CMakeLists.txt" || { echo "CMakeLists 里的 test 目录没注释掉" >&2; exit 1; }

# 第三处改动，只影响 arm32 那几颗汇编：dyncall 的 arm32 内核写的是 `%r0`…`%r15` 这种带 % 前缀的
# 寄存器名，老 binutils `as`（NDK r13b 那套，fork 的 CI 就停在上面）认这个写法，NDK r30 只有
# clang 自带汇编器，它把 `%r3` 当宏参数引用，当场报 "unexpected token in operand"。去掉 % 之后
# 就是标准 ARM 语法，寄存器编号一一对应，语义不变。x64 那批文件里的 %r15 是 x86-64 寄存器名，
# 不在本次构建的文件集里，也不要顺手改。
for f in "$TREE"/dyncall/dyncall_call_arm32_*.S "$TREE"/dyncall/dyncall_call_arm32_*.s \
         "$TREE"/dyncallback/dyncall_callback_arm32_*.S; do
    [ -f "$f" ] || continue
    [ -f "$f.orig" ] || cp "$f" "$f.orig"
    sed -e 's/%r\([0-9]\+\)/r\1/g' -e 's/%d\([0-9]\+\)/d\1/g' "$f.orig" > "$f"
done

# 需要的入口。给了 LWJGL core 目录就现数（生成码里出现过的 dc/dcb/dl 开头的名字），
# 否则退回这份名单——它是 2027-01-02 从 LWJGL 3.2.2 的 generated/c 里数出来的 61 颗。
WANT="$OUT/want-syms.txt"
mkdir -p "$OUT"
if [ -n "${LWJGL_CORE_SRC:-}" ] && [ -d "$LWJGL_CORE_SRC/src/main/c/dyncall" ]; then
    # 只数 dyncall 头里声明过、且生成码里真的写了的入口。光按 dc/dcb/dl 前缀抓会把
    # <dlfcn.h> 的 dlopen/dlsym/dlclose/dlerror 也算进来——那几颗是 libc 的，dynload
    # 只是在外面包了一层 dlLoadLibrary，两者混在一起会让上面的断言假报警。
    HDR="$LWJGL_CORE_SRC/src/main/c/dyncall"
    grep -hoE '\b(dc|dcb|dl)[A-Za-z_][A-Za-z0-9_]*[[:space:]]*\(' "$HDR"/*.h \
        | sed 's/[[:space:]]*($//' | sort -u > "$OUT/declared-syms.txt"
    grep -hoE '\b(dc|dcb|dl)[A-Za-z_][A-Za-z0-9_]*' "$LWJGL_CORE_SRC"/src/generated/c/*.c \
        "$LWJGL_CORE_SRC"/src/generated/c/linux/*.c 2>/dev/null \
        | sed 's/(.*//' | sort -u > "$OUT/referenced-syms.txt"
    comm -12 "$OUT/referenced-syms.txt" "$OUT/declared-syms.txt" > "$WANT"
    echo "按 $LWJGL_CORE_SRC 现数需要 $(wc -l < "$WANT") 颗 dyncall 入口（生成码引用 $(wc -l < "$OUT/referenced-syms.txt") 颗，其中 dyncall 声明的才算）"
else
    cat > "$WANT" <<'SYMS'
dcArgBool
dcArgChar
dcArgDouble
dcArgFloat
dcArgInt
dcArgLong
dcArgLongLong
dcArgPointer
dcArgShort
dcArgStruct
dcCallBool
dcCallChar
dcCallDouble
dcCallFloat
dcCallInt
dcCallLong
dcCallLongLong
dcCallPointer
dcCallShort
dcCallStruct
dcCallVoid
dcCloseStruct
dcDefineStruct
dcFree
dcFreeStruct
dcGetError
dcMode
dcNewCallVM
dcNewStruct
dcReset
dcStructAlignment
dcStructField
dcStructSize
dcSubStruct
dcbArgBool
dcbArgChar
dcbArgDouble
dcbArgFloat
dcbArgInt
dcbArgLong
dcbArgLongLong
dcbArgPointer
dcbArgShort
dcbArgUChar
dcbArgUInt
dcbArgULong
dcbArgULongLong
dcbArgUShort
dcbFreeCallback
dcbGetUserData
dcbInitCallback
dcbNewCallback
dlFindSymbol
dlFreeLibrary
dlGetLibraryPath
dlLoadLibrary
dlSymsCleanup
dlSymsCount
dlSymsInit
dlSymsName
dlSymsNameFromValue
SYMS
    echo "没给 LWJGL_CORE_SRC，用脚本内置的 $(wc -l < "$WANT") 颗名单"
fi

for spec in "arm64-v8a aarch64" "armeabi-v7a arm"; do
    set -- $spec
    abi="$1"; class="$2"
    case "$abi" in
        arm64-v8a)   ELF="ELF64" ;;
        armeabi-v7a) ELF="ELF32" ;;
    esac
    BD="$WORK/build-$REV-$abi"
    rm -rf "$BD"; mkdir -p "$BD" "$OUT/$abi"
    ( cd "$BD" && "$CMAKE" -G Ninja -DCMAKE_MAKE_PROGRAM="$NINJA" \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DCMAKE_BUILD_TYPE=Release -DLANG_CXX=OFF \
        -DCMAKE_TOOLCHAIN_FILE="$TOOLCHAIN" \
        -DANDROID_ABI="$abi" -DANDROID_PLATFORM=android-24 -DANDROID_STL=none \
        -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_INSTALL_PREFIX= \
        "$TREE" > cfg.log 2>&1 && "$CMAKE" --build . -j "$JOBS" > bld.log 2>&1 ) \
        || { echo "dyncall $abi 构建失败，看 $BD/cfg.log 与 $BD/bld.log"; tail -20 "$BD/bld.log" 2>/dev/null; exit 1; }
    for lib in dyncall/libdyncall_s.a dyncallback/libdyncallback_s.a dynload/libdynload_s.a; do
        src="$BD/$lib"
        [ -f "$src" ] || { echo "dyncall $abi 缺 $lib"; exit 1; }
        cp "$src" "$OUT/$abi/$(basename "$lib")"
        # 架构对不上会一路带到链接之后，在真机上变成 dlerror 里那句 "wrong ELF class"。
        "$READELF" -h "$OUT/$abi/$(basename "$lib")" | grep -q "$ELF" \
            || { echo "dyncall $abi 的 $(basename "$lib") 不是 $ELF 产物"; exit 1; }
    done
    "$NM" --defined-only --extern-only "$OUT"/$abi/lib*_s.a 2>/dev/null \
        | awk '$2 ~ /^[TDBRwi]$/ {print $3}' | sort -u > "$OUT/$abi/defined-syms.txt"
    miss="$(comm -23 "$WANT" "$OUT/$abi/defined-syms.txt" | tr '\n' ' ')"
    [ -z "$miss" ] || { echo "dyncall $abi 缺入口：$miss"; exit 1; }
    echo "dyncall $abi：三颗 .a 到位，$(wc -l < "$OUT/$abi/defined-syms.txt") 颗导出覆盖所需 $(wc -l < "$WANT") 颗，缺=[无]"
    for f in "$OUT"/$abi/lib*_s.a; do printf '    %s %s B\n' "$(basename "$f")" "$(stat -c %s "$f")"; done
    sha256sum "$OUT"/$abi/lib*_s.a | sed 's/^/    /'
done
