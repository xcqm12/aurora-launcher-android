#!/usr/bin/env bash
# 为 bionic 交叉编译 gl4es（桌面 OpenGL → OpenGL ES 翻译层），打成渲染层组件包 aurora-gl4es-<abi>.zip。
#
# 为什么需要它（三条都是实测，缺一条都推不出这个结论）：
#   1. 这颗 GPU 的驱动在 EGL 上只发布 ES 配置，要桌面 GL 3.3 core 直接回 EGL_BAD_ATTRIBUTE
#      （test11 真机原文）。26.2 及以前的 MC 只有 GL 后端，窗口层是 GLFW。
#   2. Termux 的 mesa 是 `-Dplatforms=x11,wayland` 编的（termux-packages 的 packages/mesa/build.sh），
#      没有 android EGL 平台，在安卓 Surface 上建不出窗口面——档位表里 zink / turnip / llvmpipe
#      三档只能经 termux-x11。
#   3. gl4es 是桌面 GL → GLES 的翻译层，跑在系统能给的 ES 上下文之上，直接画到窗口面。
# 许可：上游 ptitSeb/gl4es 是 MIT（仓库根的 LICENSE），与本仓库同许可，所以可以从上游源码
# 自己为 bionic 重编、按运行时组件包分发——取的是上游源码，不是别家启动器改过的成品。
# 提交与 tarball 的 sha256 都钉死，对不上就退出；包里带上上游 LICENSE 原文（MIT 的再分发要求）。
#
# 产物只有一颗：libGL.so.1（gl4es 本体，SONAME 也是它），strip 后 arm64 约 1.39 MB、arm 约 1.0 MB。
#
# 为什么不要它自带的 EGL 包装层（EGL_WRAPPER）：试编过，安卓上链不过——gl4es_eglGetProcAddress
# 引用的 gl4es_glXGetProcAddress 定义在 glx/lookup.c，而那批 GLX 源只在 CMAKE_SYSTEM_NAME=Linux
# 时才编（NDK 下是 Android，CMake 自己打的是「Not on Linux: building without GLX support」）。
# 而且用不上：老版本 GL 函数是 LWJGL 按 `org.lwjgl.opengl.libname` 直接从这颗库里取的
# （3.1.6–3.3.3 的 `GL.create()` 字节码都是 loadNative 这颗库再取址），上下文由 SDL 在系统 EGL 上建。
# 同一个原因，这颗库在安卓上一个 glX* 都不导出，想走 GLX 取址的路是死的。
#
# 能力边界（对 strip 后的导出表数过）：1,223 个 gl*，VAO / instancing / FBO blit / texStorage /
# mapBufferRange 都在；没有 UBO（glBindBufferBase）、glMemoryBarrier、debug 回调——所以它顶得住
# 1.13.2–1.21.5，顶不住 1.21.6 起用 UBO 的 RenderPearl。这不是构建缺陷，是翻译层的能力上限。
#
# 落位约定：解到运行层的 renderer 目录（启动器那侧是 `launch::renderer_lib_dir` = store/renderer/lib，
# 条目平铺、不带 lib/ 前缀，因为 `prefetch_component` 把 manifest 的 name 直接 join 在目标目录上）。
# **不进实例 natives 目录**：那里的预检会把目录里每颗 .so 都挂进全局组；这颗的 SONAME 叫 libGL.so.1，
# 留在渲染层目录里按绝对路径下发最干净。档位表里 `needs: ["lib/libGL.so.1"]` 是相对
# `android_renderer::prefix_roots` 的根（store/renderer）写的，两边指向同一个文件——
# `launch::renderer_component_pack_lands_where_the_tier_looks` 钉的就是这件事，挪任一边都会先在那里响。
# 它的 DT_NEEDED 只有 libm.so / libdl.so / libc.so，不依赖包内兄弟。
#
# 三道闸门，任一不过就 exit，不产出半成品：
#   1. ELF 类与 e_machine 对得上这档 ABI（ELF64 + AArch64 / ELF32 + ARM）；
#   2. DT_NEEDED 里没有 glibc soname，且每一项都在系统库白名单里；
#   3. 入口符号在：glGetString / glBindVertexArray / glDrawElementsInstanced / glBlitFramebuffer /
#      glMapBufferRange。
#
# 可复现性：上游的 src/gl/build_info.c 把 __DATE__ / __TIME__ 编进库（只用于一行调试日志），
# 不处理的话隔一分钟连编两次哈希就变，发布钉的 sha256 分不清「源码变了」还是「时钟变了」。
# 所以解包后把这两个宏替换成提交时刻的字面量——这是对上游源码**唯一**的一处改动，只动那行日志。
# 打上之后连编两次逐字节相同（两档都实测过）；zip 条目时间也钉到提交时刻，所以整颗包同样可复现。
#
# 实测产物（2027-01-02，NDK 30.0.14904198 / clang 21 / cmake 3.22.1，连编两次一致）：
#   arm64-v8a   libGL.so.1 1,388,416 B sha256 c5678b38…f4e3cb3｜zip 513,641 B sha256 21477937…603fbfe0
#   armeabi-v7a libGL.so.1   983,788 B sha256 e6f67446…1224c0 ｜zip 477,166 B sha256 5a82d07b…869d91
# 换 NDK 或换提交后这两行要重测再改，别照抄。
#
# 用法：
#   NDK=/path/to/ndk bash scripts/gl4es-pack.sh [aarch64|arm] [输出目录]
# 环境变量：
#   NDK              NDK 根目录（需含 build/cmake/android.toolchain.cmake）
#   GL4ES_TARBALL    已下好的源码包路径。不设就从 codeload.github.com 下——那颗 tarball 是现打的、
#                    51 MB、不支持断点续传；本机直连不通时走中转下好再指进来，哈希照样核
#   GL4ES_PACK_WORK  源码树与构建目录（默认 /tmp/gl4es-pack-<提交>）
#   CMAKE / NINJA    不设就从 NDK 所在 SDK 的 cmake/<版本>/bin 里找
#   JOBS             并行编译数，默认 32
# 需要：tar、sha256sum、python3（只用标准库，打清单和 zip）。
set -euo pipefail

COMMIT=afa2a3466a91b6e84c284e95e7586107c4cbd869
COMMIT_TIME_UTC='2026-12-19T07:41:22Z'   # 上游提交时刻，build_info.c 里那行日志的固定值取自它
TARBALL_SHA256=9d8d32f7e7b985d13d9c0aa6c3b51cd62383d935c514ce0a2bf2996caea14226
TARBALL_URL="https://codeload.github.com/ptitSeb/gl4es/tar.gz/$COMMIT"

case "${1:-aarch64}" in
    aarch64) ABI=arm64-v8a; CMAKE_ABI=arm64-v8a; CLASS=ELF64; MACHINE=AArch64 ;;
    arm)     ABI=armeabi-v7a; CMAKE_ABI=armeabi-v7a; CLASS=ELF32; MACHINE=ARM ;;
    *) echo "只支持 aarch64 / arm，收到 $1" >&2; exit 2 ;;
esac
OUT="${2:-$(pwd)/gl4es-out}"
WORK="${GL4ES_PACK_WORK:-/tmp/gl4es-pack-$COMMIT}"
JOBS="${JOBS:-32}"

HOST="$(uname -s | tr 'A-Z' 'a-z')"
case "$HOST" in
    mingw*|msys*|windows*) HOSTBIN="windows-x86_64" ;;
    linux)                 HOSTBIN="linux-x86_64" ;;
    darwin)                HOSTBIN="darwin-x86_64" ;;
    *) echo "不认识的宿主系统 $HOST" >&2; exit 1 ;;
esac
: "${NDK:?需要先 export NDK=<ndk 根目录>}"
NDK_M="$(cd "$NDK" && pwd -W 2>/dev/null || pwd)"
BIN="$NDK/toolchains/llvm/prebuilt/$HOSTBIN/bin"
READELF="$BIN/llvm-readelf.exe"; [ -x "$READELF" ] || READELF="$BIN/llvm-readelf"
STRIP="$BIN/llvm-strip.exe";     [ -x "$STRIP" ]     || STRIP="$BIN/llvm-strip"
[ -x "$READELF" ] && [ -x "$STRIP" ] || { echo "FAIL 找不到 NDK 的 llvm-readelf / llvm-strip：$BIN" >&2; exit 2; }
[ -f "$NDK/build/cmake/android.toolchain.cmake" ] || { echo "FAIL 这不是 NDK 根目录：$NDK" >&2; exit 2; }

# cmake / ninja：优先用环境变量，其次 NDK 所在 SDK 的 cmake/<版本>/bin，最后 PATH。
SDK="$(cd "$NDK/../.." && pwd)"
to_msys_path() { [ -n "$1" ] && (cd "$(dirname "$1")" && echo "$(pwd -W 2>/dev/null || pwd)/$(basename "$1")") || true; }
CMAKE="${CMAKE:-}"
NINJA="${NINJA:-}"
if [ -z "$CMAKE" ]; then
    for c in "$SDK"/cmake/*/bin/cmake.exe "$SDK"/cmake/*/bin/cmake; do
        [ -x "$c" ] && CMAKE="$c" && break
    done
fi
[ -n "$CMAKE" ] || CMAKE="$(command -v cmake || true)"
[ -n "$CMAKE" ] || { echo "FAIL 找不到 cmake，设 CMAKE=<路径>" >&2; exit 2; }
if [ -z "$NINJA" ]; then
    for n in "$SDK"/cmake/*/bin/ninja.exe "$SDK"/cmake/*/bin/ninja; do
        [ -x "$n" ] && NINJA="$n" && break
    done
fi
[ -n "$NINJA" ] || NINJA="$(command -v ninja || true)"
[ -n "$NINJA" ] || { echo "FAIL 找不到 ninja，设 NINJA=<路径>" >&2; exit 2; }
CMAKE_M="$(to_msys_path "$CMAKE")"
NINJA_M="$(to_msys_path "$NINJA")"

mkdir -p "$OUT" "$WORK"
SRC_TARBALL="$WORK/src.tar.gz"
if [ -n "${GL4ES_TARBALL:-}" ]; then
    cp "$GL4ES_TARBALL" "$SRC_TARBALL"
elif [ ! -s "$SRC_TARBALL" ] || ! echo "$TARBALL_SHA256  $SRC_TARBALL" | sha256sum -c --quiet >/dev/null 2>&1; then
    curl -fL --retry 3 -o "$SRC_TARBALL" "$TARBALL_URL"
fi
echo "$TARBALL_SHA256  $SRC_TARBALL" | sha256sum -c --quiet || { echo "FAIL 源码包 sha256 不符" >&2; exit 3; }
SRC_DIR="$WORK/src-$COMMIT"
rm -rf "$SRC_DIR"; mkdir -p "$SRC_DIR"
# 解包落在自己的工作目录里，只解这一个 tarball；产物不当可信代码看，构建一律源外。
tar -xzf "$SRC_TARBALL" -C "$SRC_DIR" --strip-components=1

# 固定 build_info.c 里的构建时刻：__DATE__ 的写法是 "Mmm dd yyyy"（日两位、个位补空格），
# 这里按提交时刻直接写死。替换必须恰好命中一次，否则说明上游挪了地方，当场停。
BUILD_INFO="$SRC_DIR/src/gl/build_info.c"
[ "$(grep -c '__DATE__, __TIME__' "$BUILD_INFO")" = 1 ] || { echo "FAIL build_info.c 里找不到唯一的 __DATE__, __TIME__" >&2; exit 3; }
sed -i 's/__DATE__, __TIME__/"Dec 19 2026", "07:41:22"/' "$BUILD_INFO"
grep -q '"Dec 19 2026", "07:41:22"' "$BUILD_INFO" || { echo "FAIL build_info.c 替换没生效" >&2; exit 3; }

# 开关（对着上游 CMakeLists 读的，不是照抄提示）：
#   ANDROID=ON   加 -DANDROID -DNOX11 -DNO_GBM -DDEFAULT_ES=2；注意 gl4es 的 option(ANDROID) 在
#                CMP0077 未设时会先清掉 NDK 工具链设的同名普通变量，所以这一条必须显式给
#   NOX11=ON     不找 X11（EGL_NO_X11 / NOX11）
#   STATICLIB=OFF 出 shared
#   -Wno-dev     压掉上面那条 CMP0077 的开发者提示
# 上游把产物写进**源码树**的 lib/ 下（CMAKE_OUTPUT_DIRECTORY 指回源码），不是构建目录。
BUILD="$WORK/build-$CMAKE_ABI"
rm -rf "$BUILD"
"$CMAKE_M" -S "$(to_msys_path "$SRC_DIR")" -B "$(to_msys_path "$BUILD")" -G Ninja -Wno-dev \
    -DCMAKE_MAKE_PROGRAM="$NINJA_M" \
    -DCMAKE_TOOLCHAIN_FILE="$NDK_M/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI="$CMAKE_ABI" -DANDROID_PLATFORM=android-24 \
    -DCMAKE_BUILD_TYPE=Release \
    -DANDROID=ON -DNOX11=ON -DSTATICLIB=OFF >/dev/null
"$CMAKE_M" --build "$(to_msys_path "$BUILD")" --target GL -j "$JOBS" >/dev/null
[ -f "$SRC_DIR/lib/libGL.so.1" ] || { echo "FAIL 构建没产出 lib/libGL.so.1" >&2; exit 3; }

STAGE="$WORK/stage-$CMAKE_ABI"
rm -rf "$STAGE"; mkdir -p "$STAGE"
cp "$SRC_DIR/lib/libGL.so.1" "$STAGE/libGL.so.1"
"$STRIP" --strip-unneeded "$STAGE/libGL.so.1"
cp "$SRC_DIR/LICENSE" "$STAGE/LICENSE.gl4es"

echo "== 闸门 1：ELF 类与 e_machine（$ABI 要 $CLASS / $MACHINE）"
CLASS_GOT="$("$READELF" -h "$STAGE/libGL.so.1" | sed -n 's/^  *Class: *//p')"
MACHINE_GOT="$("$READELF" -h "$STAGE/libGL.so.1" | sed -n 's/^  *Machine: *//p')"
[ "$CLASS_GOT" = "$CLASS" ] || { echo "  ELF 类是 $CLASS_GOT，不是 $CLASS" >&2; exit 4; }
[ "$MACHINE_GOT" = "$MACHINE" ] || { echo "  e_machine 是 $MACHINE_GOT，不是 $MACHINE" >&2; exit 4; }
[ "$("$READELF" -d "$STAGE/libGL.so.1" | sed -n 's/.*SONAME.*\[\(.*\)\]/\1/p')" = "libGL.so.1" ] \
    || { echo "  SONAME 不是 libGL.so.1" >&2; exit 4; }
echo "  ok $CLASS_GOT / $MACHINE_GOT / SONAME libGL.so.1"

echo "== 闸门 2：没有 glibc soname，依赖全在系统库白名单里"
# 这颗库在运行期自己 dlopen libGLESv2 / libEGL，所以 DT_NEEDED 只有 C 运行库那三颗。
SYSTEM_LIBS='libc.so libm.so libdl.so liblog.so libandroid.so libEGL.so libGLESv1_CM.so libGLESv2.so libGLESv3.so'
NEEDS="$("$READELF" -d "$STAGE/libGL.so.1" | sed -n 's/.*NEEDED.*\[\(.*\)\]/\1/p')"
[ -n "$NEEDS" ] || { echo "  解析不出 DT_NEEDED，不看不清的包" >&2; exit 4; }
for need in $NEEDS; do
    case "$need" in
        libc.so.6|libpthread*|librt.so*|libstdc++*|ld-linux*) echo "  有 glibc 依赖：$need" >&2; exit 4 ;;
    esac
    case " $SYSTEM_LIBS " in *" $need "*) ;; *) echo "  依赖 $need 不在系统库白名单里" >&2; exit 4 ;; esac
done
echo "  ok $(echo $NEEDS)"

echo "== 闸门 3：入口符号"
check() { # check <symbol>
    "$READELF" --dyn-syms -W "$STAGE/libGL.so.1" | awk '$5=="GLOBAL" && $7!="UND" {print $8}' | sed 's/@.*//' \
        | grep -qx "$1" && echo "  ok $1" || { echo "  libGL.so.1 里找不到 $1" >&2; exit 5; }
}
check glGetString
check glBindVertexArray
check glDrawElementsInstanced
check glBlitFramebuffer
check glMapBufferRange
EXPORTED="$("$READELF" --dyn-syms -W "$STAGE/libGL.so.1" | awk '$5=="GLOBAL" && $7!="UND" {print $8}' | sed 's/@.*//' | grep -c '^gl')"
echo "  导出 gl* $EXPORTED 个"

python3 - "$STAGE" "$ABI" "$OUT" "$COMMIT_TIME_UTC" <<'PY'
import hashlib, json, os, sys, zipfile
stage, abi, out, stamp = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
# 清单沿用组件包的形状（abi + files[name,size,sha256]），启动器那套逐颗校验的代码直接复用。
names = sorted(n for n in os.listdir(stage) if n == 'libGL.so.1' or n == 'LICENSE.gl4es')
files = []
for n in names:
    blob = open(os.path.join(stage, n), 'rb').read()
    files.append({'name': n, 'size': len(blob), 'sha256': hashlib.sha256(blob).hexdigest()})
manifest = {'abi': abi, 'component': 'gl4es', 'files': files}
# zip 条目默认带落盘文件的 mtime，那样库可复现、包却每次不同。条目时间统一钉到提交时刻。
year, month, day = int(stamp[0:4]), int(stamp[5:7]), int(stamp[8:10])
hour, minute, second = int(stamp[11:13]), int(stamp[14:16]), int(stamp[17:19])
date_time = (year, month, day, hour, minute, second)
def put(z, name, blob):
    info = zipfile.ZipInfo(name, date_time=date_time)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = 0o644 << 16
    z.writestr(info, blob)
zip_path = os.path.join(out, 'aurora-gl4es-%s.zip' % abi)
with zipfile.ZipFile(zip_path, 'w') as z:
    for entry in files:
        put(z, entry['name'], open(os.path.join(stage, entry['name']), 'rb').read())
    put(z, 'manifest.json', json.dumps(manifest, ensure_ascii=False, indent=1).encode('utf-8'))
for entry in files:
    print('   ', entry['name'], entry['size'], entry['sha256'])
print('  -> %s (%d B)' % (os.path.basename(zip_path), os.path.getsize(zip_path)))
PY

echo "完成：$OUT/aurora-gl4es-$ABI.zip"
