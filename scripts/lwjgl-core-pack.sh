#!/usr/bin/env bash
# 为 bionic 交叉编译 LWJGL 3.4.3 的 core 家族原生层，产出随 APK 装的
#   liblwjgl.so / liblwjgl_opengl.so / liblwjgl_stb.so
#
# 名字里的 core 指「core 家族」：这三颗同属上游 config/linux/build.xml 里纯可移植 C 的那一批，
# 完全不碰窗口层（窗口是 glfw/sdl 模块的事），所以共用一套 NDK 配置、一次构建出齐。
#
# 为什么要有这个脚本：MC 26.4.1 的 NativeLibrariesBootstrap 里七个 loader 只有
# tryLoadingVulkan() 自带 catch(Throwable)，其余任一加载失败都当场致命；真机读到的实际
# 加载顺序是 OpenAL,SDL,spvc,freetype,OpenGL,shaderc,STB。Mojang 的
# lwjgl-3.4.3-mojang-natives-*.jar 里只有 glibc 版 `linux/x64/org/lwjgl/liblwjgl.so`
# （DT_NEEDED 是 libc.so.6/libdl.so.2/libpthread.so.0），bionic 在 ELF 类别这一步就拒，
# 所以这几颗只能自己编。上游 LWJGL 是 BSD-3-Clause，与 MIT 自研线兼容——取的是上游源码，
# 不是别家启动器改过的成品（Pojav 的 lwjgl3-android fork 是 GPL，构建脚本也不抄）。
#
# 用法：
#   NDK=/path/to/ndk bash scripts/lwjgl-core-pack.sh [输出目录]
# 需要的环境变量（没有就按 NDK 默认路径推）：
#   NDK              NDK 根目录，需含 toolchains/llvm/prebuilt/<host>/bin/clang
#   LwjglTag         上游 tag，默认 3.4.3；3.3.x 与 3.4.x 走 libffi，3.2.2 / 3.1.6 这一代
#                    走 dyncall（脚本按生成码里有没有 org_lwjgl_system_dyncall_*.c 现判，
#                    再调同目录 dyncall-pack.sh 编三颗 .a 链进 core）
#   LWJGL_PACK_WORK  源码树目录（默认 /tmp/lwjgl-pack-<tag>；宿主清理程序会清 /tmp，
#                    长期用建议指到一个不会被清的目录）
#   JOBS             并行编译数，默认 nproc
set -euo pipefail

LWJGL_TAG="${LwjglTag:-3.4.3}"
# Git Bash 的 tar 会把 `C:/x` 里的 `C:` 当成远端主机名（"Cannot connect to C: resolve failed"），
# 而宿主上习惯从 Windows 侧传路径过来，所以进门先归一成 POSIX 写法。
topath() {
    if command -v cygpath >/dev/null 2>&1; then cygpath -u "$1"; else printf '%s\n' "$1"; fi
}
OUT="$(topath "${1:-$(pwd)/lwjgl-out}")"
WORK="$(topath "${LWJGL_PACK_WORK:-/tmp/lwjgl-pack-$LWJGL_TAG}")"
ROOT="$WORK/lwjgl3-$LWJGL_TAG/modules/lwjgl"
SRC="$ROOT/core/src"
TARBALL="https://codeload.github.com/lwjgl/lwjgl3/tar.gz/refs/tags/$LWJGL_TAG"
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 8)}"

HOST="$(uname -s | tr 'A-Z' 'a-z')"
case "$HOST" in
    mingw*|msys*|windows*) HOSTBIN="windows-x86_64" ;;
    linux)                 HOSTBIN="linux-x86_64" ;;
    darwin)                HOSTBIN="darwin-x86_64" ;;
    *) echo "不认识的宿主系统 $HOST" >&2; exit 1 ;;
esac
: "${NDK:?需要先 export NDK=<ndk 根目录>}"
BIN="$NDK/toolchains/llvm/prebuilt/$HOSTBIN/bin"
CL="$BIN/clang.exe"
[ -x "$CL" ] || CL="$BIN/clang"
CX="$BIN/clang++.exe"
[ -x "$CX" ] || CX="$BIN/clang++"
READELF="$BIN/llvm-readelf.exe"
[ -x "$READELF" ] || READELF="$BIN/llvm-readelf"
STRIP="$BIN/llvm-strip.exe"
[ -x "$STRIP" ] || STRIP="$BIN/llvm-strip"

if [ ! -d "$SRC" ]; then
    mkdir -p "$WORK"
    curl -fL --retry 3 -o "$WORK/src.tar.gz" "$TARBALL"
    # 解包落在自己的工作目录里，且只解这一个 tarball；产物不当可信代码看。
    tar -xzf "$WORK/src.tar.gz" -C "$WORK"
fi

# liburing 要额外的内核头、UIO.c 要的 process_vm_readv/writev 在 bionic 里根本没有，这两块照旧去掉。
# libffi 相反，带那套绑定的那一代必须编进来：回调机制在类初始化里就直接调 native 的 FFI_TYPE_DOUBLE()，
# 少了它真机上 MC 会死在 NoClassDefFoundError（test10 现场），实现由同目录的 libffi-pack.sh 供给。
# 但它是按 tag 现判的（`HAS_LIBFFI`）：3.2.2 / 3.1.6 的树里根本没有 `org_lwjgl_system_libffi_*.c`。
# opengl 去掉 WGL.c（Windows 专有），stb 全是可移植 C。
fn_liblwjgl() {
    ls "$SRC"/main/c/*.c
    ls "$SRC"/generated/c/*.c
    ls "$SRC"/generated/c/linux/*.c | grep -vE "liburing|_UIO"
    # 3.2.x 的树里还有一颗 main/c/linux/wrap_memcpy.c，上游把它链进 core 是为了绕开
    # glibc 2.14 拆分 memcpy 的兼容问题——实现是 `__asm__(".symver old_memcpy,memcpy@GLIBC_2.2.5")`。
    # bionic 没有符号版本表，照抄会在链接期造出一个 `memcpy@GLIBC_2.2.5` 的未定义引用，
    # 运行时报 "cannot locate symbol ... version GLIBC_2.2.5"，所以这颗不收。
}
fn_liblwjgl_opengl() { ls "$ROOT"/opengl/src/generated/c/*.c | grep -v 'org_lwjgl_opengl_WGL.c'; }
fn_liblwjgl_stb()    { ls "$ROOT"/stb/src/generated/c/*.c; }

# libffi 静态接进 liblwjgl.so，不单独出一颗 .so：它的内部符号靠 FFI_HIDDEN 收在 liblwjgl
# 里最干净，也少一次 dlopen 预检。产物是目标文件目录 + 配置头目录，两边共用同一份 ffi.h
# （FFICIF.c/FFIClosure.c 会把 offsetof/sizeof 交给 Java 侧分配，布局只能有一份）。
FFI_OUT="${LIBFFI_OUT:-$OUT/libffi}"
# libffi 只在带那套绑定的那一代才编：`org.lwjgl.system.libffi` 的生成码是 3.3 之后才进 core 的，
# 3.2.2 / 3.1.6 的 generated/c 里没有 `org_lwjgl_system_libffi_*.c`，树里也没有 vendored 头。
# 按 tag 现判，不按「>= 3.3」写死：判据就是产物里到底有没有那三个绑定。
HAS_LIBFFI=0
if ls "$SRC"/generated/c/org_lwjgl_system_libffi_*.c >/dev/null 2>&1; then
    HAS_LIBFFI=1
    bash "$(dirname "${BASH_SOURCE[0]}")/libffi-pack.sh" "$FFI_OUT" "$SRC"
else
    echo "LWJGL $LWJGL_TAG 的 core 不带 libffi 绑定，跳过 libffi-pack.sh"
fi

# 回调机制的另一半：3.2.x 及以前用 dyncall（3.3 起才是 libffi），生成码在
# generated/c/org_lwjgl_system_dyncall_*.c，一共要 61 个 dc*/dcb*/dl* 入口。头是 vendored 的
# （main/c/dyncall/），实现没有，所以同目录的 dyncall-pack.sh 现编三颗静态库链进来。
# 这两代是互斥的：同一棵 core 树不会同时有 libffi 与 dyncall 绑定，判据也照这个来。
DYC_OUT="${DYNCALL_OUT:-$OUT/dyncall}"
HAS_DYNCALL=0
if ls "$SRC"/generated/c/org_lwjgl_system_dyncall_*.c >/dev/null 2>&1; then
    HAS_DYNCALL=1
    LWJGL_CORE_SRC="$SRC" bash "$(dirname "${BASH_SOURCE[0]}")/dyncall-pack.sh" "$DYC_OUT"
fi

mkdir -p "$OUT"
for abi in arm64-v8a armeabi-v7a; do
    case "$abi" in
        arm64-v8a)   TRIPLE="--target=aarch64-linux-android24"; ARCHDEFINE=-DLWJGL_arm64 ;;
        armeabi-v7a) TRIPLE="--target=armv7a-linux-androideabi24"; ARCHDEFINE=-DLWJGL_arm32 ;;
    esac
    # 编译行抄上游 config/linux/build.xml 的对应目标，只把 gcc 换成 NDK clang；
    # 上游的 -Werror 在这里关掉：vendored stb 头与 194 个 GL 绑定在新 clang 上的告警
    # 不是我们的代码问题，卡住构建没有意义。
    COMMON=("$TRIPLE" -std=gnu11 -O2 -fPIC -pthread -DNDEBUG -DLWJGL_LINUX "$ARCHDEFINE"
            -U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0 -D_GNU_SOURCE -D_FILE_OFFSET_BITS=64
            -I "$SRC/main/c" -I "$SRC/main/c/linux")

    build() { # build <stem> <include-args...> -- <link-args...>
        local stem="$1"; shift
        local inc=() link=()
        while [ "$1" != "--" ]; do inc+=("$1"); shift; done; shift
        link=("$@")
        local obj="$OUT/obj-$abi-$stem" list="fn_$stem"
        rm -rf "$obj"; mkdir -p "$obj"
        local n=0 f
        for f in $("$list"); do
            # 不用 xargs + sh -c 拼命令串：路径与多行参数在 Git Bash 里会被拆坏。
            "$CL" "${COMMON[@]}" "${inc[@]}" -c "$f" -o "$obj/$(basename "$f" .c).o" &
            n=$((n + 1))
            [ $((n % JOBS)) -eq 0 ] && wait
        done
        wait
        # 编译是后台跑的，`wait` 只带最后那个任务的退出码，所以「少编了几颗」必须由数量兜住。
        # 3.2.2 那次就是这样蒙过去的：dyncall / X11 那几条 fatal error 之后仍然链出了
        # liblwjgl.so，只是 java_exports 少了 800 颗——不拦的话到真机上才变成点名报错。
        made="$(ls -1 "$obj"/*.o 2>/dev/null | wc -l)"
        [ "$made" -eq "$n" ] || { echo "$stem-$abi：源文件 $n 颗，目标文件只有 $made 颗（上面有编译失败的报错）" >&2; exit 1; }
        # EXTRA_OBJ 里的目标文件单独放一个目录、只在链接时并入，不与本模块的 .o 混名。
        "$CL" "$TRIPLE" -shared -o "$OUT/$stem-$abi.so" "$obj"/*.o ${EXTRA_OBJ[@]+"${EXTRA_OBJ[@]}"} "${link[@]}"
        "$STRIP" "$OUT/$stem-$abi.so"
        rm -rf "$obj"
    }

    FFI_INC=()
    if [ "$HAS_LIBFFI" = 1 ]; then
        [ -n "$(ls -A "$FFI_OUT/ffi-obj-$abi" 2>/dev/null)" ] || { echo "缺 $FFI_OUT/ffi-obj-$abi（libffi-pack.sh 没出目标文件）"; exit 1; }
        EXTRA_OBJ=("$FFI_OUT"/ffi-obj-"$abi"/*.o)
        FFI_INC=(-I "$FFI_OUT/ffi-cfg-$abi")
        # 上游按架构拆的头里没有的那批 ffi_abi 名字（LWJGL 的合并头把它们写成 -1），
        # 由 libffi-pack.sh 现判现落成一行一个的 -D 参数；缺这个文件就当没有缺口。
        ABID="$FFI_OUT/ffi-cfg-$abi/abi-defs.txt"
        if [ -s "$ABID" ]; then
            mapfile -t FFI_ABI_DEFS < "$ABID"
            echo "$abi 补 $(wc -l < "$ABID") 个 ffi_abi 占位常量：$(tr '\n' ' ' < "$ABID")"
        else
            FFI_ABI_DEFS=()
        fi
    else
        EXTRA_OBJ=()
        FFI_ABI_DEFS=()
    fi
    DYC_INC=()
    if [ "$HAS_DYNCALL" = 1 ]; then
        # 三颗静态库排在 core 自己的目标文件之后并入链接行，顺序与上游
        # config/linux/build.xml 的 <link>（libdyn*.a 再 -ldl）一致。
        for a in libdyncall_s.a libdyncallback_s.a libdynload_s.a; do
            [ -f "$DYC_OUT/$abi/$a" ] || { echo "缺 $DYC_OUT/$abi/$a（dyncall-pack.sh 没出这颗）"; exit 1; }
            EXTRA_OBJ+=("$DYC_OUT/$abi/$a")
        done
        # main/c/dyncall 是 vendored 的 dyncall 头；x11 那颗空壳目录是为了顶掉
        # LinuxLWJGL.h 里的 <X11/X.h> 与 <X11/Xlib.h>（生成码实际一个 Xlib 符号都不用）。
        # -include stdio.h：这一代的 org_lwjgl_system_Callback.c / ThreadLocalUtil.c 直接用
        # fprintf / stderr / snprintf 而不引 <stdio.h>，在 glibc 上靠 <jni.h> 顺手带进来的
        # stdio.h 过（NIDL 时代 jni.h 里有 #include <stdio.h>），bionic 的 jni.h 是干净的，
        # 于是 clang 报 "use of undeclared identifier 'stderr'"。强制先注入 stdio.h，
        # 语义与上游在 glibc 上编译时一致，不去改上游源码。
        DYC_INC=(-I "$SRC/main/c/dyncall" -I "$(dirname "${BASH_SOURCE[0]}")/lwjgl-core-shim/x11" -include stdio.h)
    fi
    build liblwjgl \
        ${FFI_INC[@]+"${FFI_INC[@]}"} \
        ${FFI_ABI_DEFS[@]+"${FFI_ABI_DEFS[@]}"} \
        ${DYC_INC[@]+"${DYC_INC[@]}"} \
        -I "$SRC/main/c/linux/liburing" -I "$SRC/main/c/linux/liburing/include" \
        -- -ldl -llog
    # libffi 的目标文件只喂给 core；opengl/stb 用不到回调机制，接进去只会白胖几十 KiB。
    EXTRA_OBJ=()
    build liblwjgl_opengl -I "$ROOT/opengl/src/main/c" -- -ldl -llog
    build liblwjgl_stb -isystem "$ROOT/stb/src/main/c" -- -lm -ldl -llog

    for stem in liblwjgl liblwjgl_opengl liblwjgl_stb; do
        so="$OUT/$stem-$abi.so"
        # 符号数要当场数出来给人看：core 的 org.lwjgl.system.JNI 一类就有 1,775 个 native
        # 方法，少一个都会在真机上变成一条 Lazy 的 UnsatisfiedLinkError。
        n="$("$READELF" --dyn-syms "$so" | grep -c 'Java_org_lwjgl' || true)"
        echo "$stem-$abi.so java_exports=$n"
        # DT_NEEDED 必须是 bionic 那一套；出现 libc.so.6 就说明混进了 glibc 依赖。
        "$READELF" -d "$so" | grep NEEDED | sed 's/^/    NEEDED /'
        sha256sum "$so"
    done
done
