#!/usr/bin/env bash
# 为 bionic 交叉编译 GLFW 3.5.1 + 我们自己的 SDL3 平台后端，出随 APK 装的 libglfw.so。
#
# 为什么要有这颗库（都是实测）：1.13.2 – 26.2 的版本 JSON 里窗口层是 `org.lwjgl:lwjgl-glfw`，
# Java 侧建窗口前一定要 dlopen 到一颗 bionic 的 `libglfw.so`；26.3 起换成 `lwjgl-sdl`，那颗库
# 我们早就有（`libSDL3.so`，随 APK 装、由 SDLActivity 用 System.loadLibrary 装上）。
# 本仓库此前全树 `libglfw*` 零命中，所以那一整代只能停在「缺窗口层」这条拒绝理由上。
#
# 为什么不照 1.19.2 引用的那 48 个入口点手写一颗垫片：六份 lwjgl-glfw jar
# （3.1.6 / 3.2.2 / 3.3.1 / 3.3.2 / 3.3.3 / 3.4.1）的 `glfw*` 并集是 **160 个**，而
# `org.lwjgl.glfw.GLFW` 一个类在 `<clinit>` 里就要一次性解析 117 个（3.3.1）/ 125 个（3.4.1）
# 函数指针字段——缺一个就是类初始化抛，游戏连栈都看不到。手写 160 个函数等于把上游三年的行为
# 全部重写一遍；改成「上游 GLFW 为 bionic 编 + 只补一个后端」，实测分工是：
#   131 个导出由上游直接给（关掉 Win32/Cocoa/Wayland/X11 之后仍然编得出来的那批公共入口点），
#    29 个由 scripts/glfw-shim/aurora_glfw_stubs.c 补（原生句柄获取器 21 + IME/preedit 7 +
#    glfwFreeCallbacks 1，理由逐条写在那份文件里），
#     1 个平台后端 scripts/glfw-shim/aurora_glfw_sdl.c 走 `_GLFWplatform` 那张 71 槽的表。
#   131 + 29 = 160，闸门 3 逐名核对「并集 ⊆ 产物导出表」，少一个就 exit，不出半成品。
#
# 对上游源码只动三处（都是精确匹配、命中数不是 1 就当场停）：
#   1) src/platform.c 的 supportedPlatforms[] 里加一条 `{ GLFW_PLATFORM_NULL, _glfwConnectAuroraSdl }`。
#      上游那些条目全在 `#if defined(_GLFW_*)` 门里，我们那一版这些门全关，于是 count == 0，
#      `_glfwSelectPlatform(GLFW_ANY_PLATFORM, ...)` 直接报「This binary only supports the Null
#      platform」——一条都不注册的话连后端都进不去。加进去之后 count == 1，走上面那条现成的
#      「只有一个候选就直接用它」短路；而显式点名 NULL 仍然先撞上上游那句
#      `if (desiredID == GLFW_PLATFORM_NULL) return _glfwConnectNull(...)`，纯 null 后端照旧可达。
#      复用 GLFW_PLATFORM_NULL 这个 ID，所以 `_glfwPlatformSupported` 那张 ID 白名单也不用改。
#   2) 版本串里那个 `" Null"` 后面追加 ` aurora-sdl`：这颗库既不是纯 null 也不是桌面后端，
#      真机日志里必须分得出来（闸门 5 就是按 .rodata 里有没有这个指纹判补丁生效）。
#   3) src/CMakeLists.txt 的源文件列表尾上补那两颗 .c。
#
# 后端为什么落在 SDL3 而不是自己写 EGL：26.3 那一代已经把「SDL 拿 Surface、SDL 建上下文」这条路
# 真机跑通过（test24：`Created window using SDL video driver: android` + Vulkan/Adreno + 主菜单上屏），
# 而 GLFW 的 Android Surface 只有一条 EGL/X11 路。同一份 libSDL3.so、同一个 SDLActivity、同一个
# Surface，GLFW 世代只是把 Java 侧的调用从 `org.lwjgl.sdl` 换成 `org.lwjgl.glfw`，窗口层不用再换一家。
# 我们的后端不自建 EGL 表面，上下文全交 SDL，所以这颗库不需要 libEGL 的 soname 候选表，也不碰 X11。
#
# 落位：产物叫 `libglfw-<abi>.so` 放进 `$LWAND`（默认 C:\aurora-android\lwandroid），由
# `release-apk-abi.sh` 的 stem 名单拷进 jniLibs 的 `<abi>/libglfw.so`，再由
# `launch::LWJGL_BUNDLED_LIBS` 里 `lwjgl-glfw` 那一条复制进实例 natives 目录——
# 那是 `android_renderer::glfw_candidates` 探的第一站。**不进 gl4es 那个组件包**：gl4es 是
# 1.39 MB 的翻译层，按组件包按需下载才划算；这颗实测 arm64 111,784 B / armv7 75,760 B，且缺它等于那一整代直接进不去。
#
# 五道闸门，任一不过就 exit，不产出半成品：
#   1. ELF 类 / e_machine / SONAME == libglfw.so；
#   2. DT_NEEDED 全在系统库白名单里且必须有 libSDL3.so（出现 libc.so.6 之类 glibc soname 即失败）；
#   3. 导出面 ⊇ scripts/glfw-shim/glfw-exports.txt 那 160 个名字；
#   4. 未定义符号逐个能在「链的那颗 libSDL3.so」+「NDK sysroot 的 DT_NEEDED 那几颗」里找到定义——
#      少一个符号在真机上就是一条 dlopen 失败，比链接报错难查得多；
#   5. .rodata 里有 `aurora-sdl`（第 2 处补丁真的生效）且导出表里没有 `glfwInitWin32` 那类平台入口。
#
# 用法：
#   NDK=/path/to/ndk bash scripts/glfw-pack.sh [aarch64|arm|both]
# 环境变量：
#   NDK            NDK 根目录（需含 build/cmake/android.toolchain.cmake）
#   GLFW_TARBALL   已下好的源码包路径。不设就从 github.com 下载（本机直连不通时先走中转下好再指进来，哈希照样核）
#   GLFW_PACK_WORK 源码树与构建目录（默认 /tmp/glfw-pack-<版本>）
#   LWAND          产物目录（默认 /c/aurora-android/lwandroid）
#   SDL3_ARM64 / SDL3_ARM  用来链接的那颗 libSDL3.so（默认 $LWAND/libSDL3-<abi>.so）
#   CMAKE / NINJA  不设就从 NDK 所在 SDK 的 cmake/<版本>/bin 里找
#   JOBS           并行编译数，默认 32
# 需要：tar、sha256sum、python3（只用标准库）。
set -euo pipefail

VERSION=3.5.1
TARBALL_SHA256=5234f4f29473e9a06bc7847d8371858dd135d38466eeeaa652fdc9f8f9ff0c20
TARBALL_URL="https://github.com/glfw/glfw/releases/download/$VERSION/glfw-$VERSION.tar.gz"
# 上游 tarball 里没有我们这三份垫片源；从仓库里取，改一次编一次，不放进 WORK 手改。
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SHIM="$REPO/scripts/glfw-shim"
EXPORTS_TXT="$SHIM/glfw-exports.txt"

LWAND="${LWAND:-/c/aurora-android/lwandroid}"
WORK="${GLFW_PACK_WORK:-/tmp/glfw-pack-$VERSION}"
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
SYSROOT="$NDK/toolchains/llvm/prebuilt/$HOSTBIN/sysroot/usr/lib"
for f in aurora_glfw_sdl.c aurora_glfw_stubs.c aurora_scancode_cases.h; do
    [ -s "$SHIM/$f" ] || { echo "FAIL 缺垫片源 $SHIM/$f" >&2; exit 2; }
done
[ -s "$EXPORTS_TXT" ] || { echo "FAIL 缺导出名单 $EXPORTS_TXT" >&2; exit 2; }

# cmake / ninja：优先环境变量，其次 NDK 所在 SDK 的 cmake/<版本>/bin，最后 PATH。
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
        [ -n "$n" ] && NINJA="$n" && break
    done
fi
[ -n "$NINJA" ] || NINJA="$(command -v ninja || true)"
[ -n "$NINJA" ] || { echo "FAIL 找不到 ninja，设 NINJA=<路径>" >&2; exit 2; }
CMAKE_M="$(to_msys_path "$CMAKE")"
NINJA_M="$(to_msys_path "$NINJA")"

case "${1:-aarch64}" in
    aarch64) ABIS="aarch64" ;;
    arm)     ABIS="arm" ;;
    both)    ABIS="aarch64 arm" ;;
    *) echo "只支持 aarch64 / arm / both，收到 $1" >&2; exit 2 ;;
esac

mkdir -p "$WORK"
SRC_TARBALL="$WORK/src.tar.gz"
if [ -n "${GLFW_TARBALL:-}" ]; then
    cp "$GLFW_TARBALL" "$SRC_TARBALL"
elif [ ! -s "$SRC_TARBALL" ] || ! echo "$TARBALL_SHA256  $SRC_TARBALL" | sha256sum -c --quiet >/dev/null 2>&1; then
    curl -fL --retry 3 -o "$SRC_TARBALL" "$TARBALL_URL"
fi
echo "$TARBALL_SHA256  $SRC_TARBALL" | sha256sum -c --quiet || { echo "FAIL 源码包 sha256 不符" >&2; exit 3; }
SRC_DIR="$WORK/glfw-$VERSION"
rm -rf "$SRC_DIR"; mkdir -p "$SRC_DIR"
# 解包落在自己的工作目录里，只解这一个 tarball；产物不当可信代码看，构建一律源外。
tar -xzf "$SRC_TARBALL" -C "$SRC_DIR" --strip-components=1

cp "$SHIM/aurora_glfw_sdl.c" "$SHIM/aurora_glfw_stubs.c" "$SHIM/aurora_scancode_cases.h" "$SRC_DIR/src/"

# 三处补丁，逐处要求恰好命中一次；命中数不对就停——上游挪了地方比编出一个没补丁的库好发现。
python3 - "$SRC_DIR" <<'PY'
import io, sys
root = sys.argv[1]
plat = root + "/src/platform.c"
cmak = root + "/src/CMakeLists.txt"

def read(p):
    return io.open(p, encoding="utf-8", newline="").read()

def write(p, s):
    io.open(p, "w", encoding="utf-8", newline="").write(s)

# --- 1) 注册后端：先放前置声明（初始化列表里不能写声明），再往表里塞那一条 ---
s = read(plat)
proto_anchor = "static const struct\n{\n    int ID;\n"
assert s.count(proto_anchor) == 1, ("platform.c 里前置声明锚点命中 %d 次" % s.count(proto_anchor))
proto = ("// aurora: bionic 上没有 Win32/Cocoa/Wayland/X11，唯一的窗口层后端是 SDL3（aurora_glfw_sdl.c）\n"
         "GLFWbool _glfwConnectAuroraSdl(int platformID, _GLFWplatform* platform);\n\n")
assert "_glfwConnectAuroraSdl" not in s, "platform.c 已经打过补丁了"
s = s.replace(proto_anchor, proto + proto_anchor, 1)

entry_anchor = "} supportedPlatforms[] =\n{\n"
assert s.count(entry_anchor) == 1, ("platform.c 里表锚点命中 %d 次" % s.count(entry_anchor))
entry = ('    // aurora: 复用 NULL 这个 ID，所以 _glfwPlatformSupported 的白名单不用动；\n'
         '    // 显式点名 GLFW_PLATFORM_NULL 仍会先走上游那句 _glfwConnectNull，纯 null 后端照旧可达。\n'
         '    { GLFW_PLATFORM_NULL, _glfwConnectAuroraSdl },\n')
s = s.replace(entry_anchor, entry_anchor + entry, 1)

# --- 2) 版本串指纹 ---
ver_anchor = '        " Null"\n'
assert s.count(ver_anchor) == 1, ("platform.c 里版本串锚点命中 %d 次" % s.count(ver_anchor))
s = s.replace(ver_anchor, '        " Null aurora-sdl"\n', 1)
write(plat, s)

# --- 3) 源文件列表 ---
c = read(cmak)
src_anchor = "null_init.c null_monitor.c null_window.c null_joystick.c)"
assert c.count(src_anchor) == 1, ("CMakeLists.txt 里源文件锚点命中 %d 次" % c.count(src_anchor))
c = c.replace(src_anchor,
              "null_init.c null_monitor.c null_window.c null_joystick.c\n"
              "                 aurora_glfw_sdl.c aurora_glfw_stubs.c)", 1)
write(cmak, c)
print("patched: platform.c x2 + version string, CMakeLists.txt x1")
PY

# SDL3 的头：只为 `#include <SDL3/SDL.h>` 这一条，链接用的是 $LWAND 里那颗成品。
# 默认在 SDL 源码树里找（`build-sdl-arm.sh` / arm64 那套用的同一棵树），找不到就要求显式指路——
# 没有头就没法编后端，别编到一半才报「找不到 SDL3/SDL.h」。
if [ -z "${SDL_INC:-}" ]; then
    for d in /c/aurora-android/sdl/src/libsdl-org-SDL-*/include "$LWAND/../sdl/include"; do
        [ -f "$d/SDL3/SDL.h" ] && SDL_INC="$d" && break
    done
fi
[ -n "${SDL_INC:-}" ] && [ -f "$SDL_INC/SDL3/SDL.h" ] || { echo "FAIL 找不到 SDL3/SDL.h，设 SDL_INC=<含 SDL3/ 的 include 目录>" >&2; exit 2; }
SDL_INC_M="$(to_msys_path "$SDL_INC")"
echo "SDL3 头目录：$SDL_INC"

build_one() { # build_one <aarch64|arm>
    local kind="$1" ABI CLASS MACHINE TRIPLE SDLVAR
    case "$kind" in
        aarch64) ABI=arm64-v8a; CLASS=ELF64; MACHINE=AArch64; TRIPLE=aarch64-linux-android; SDLVAR=SDL3_ARM64 ;;
        arm)     ABI=armeabi-v7a; CLASS=ELF32; MACHINE=ARM;   TRIPLE=arm-linux-androideabi; SDLVAR=SDL3_ARM ;;
    esac
    local SDL="${!SDLVAR:-$LWAND/libSDL3-$ABI.so}"
    [ -f "$SDL" ] || { echo "FAIL 找不到用来链接的 $SDL（先跑 build-sdl-arm.sh / arm64 那套）" >&2; return 1; }
    local SDL_M BUILD OUT_SO
    SDL_M="$(to_msys_path "$SDL")"
    BUILD="$WORK/build-$ABI"
    rm -rf "$BUILD"
    echo "=== $ABI：configure"
    # 平台后端全关（GLFW_BUILD_X11 / GLFW_BUILD_WAYLAND 显式 OFF；Win32/Cocoa 由宿主判定，安卓上本来就不开），
    # 只留我们那一个后端。libSDL3.so 直接按路径链进去：这样 DT_NEEDED 记的是它的 SONAME，
    # 而「我们的后端引用的 SDL 符号到底存不存在」由链接器当场回答，不用等到真机 dlopen 失败。
    "$CMAKE_M" -S "$(to_msys_path "$SRC_DIR")" -B "$(to_msys_path "$BUILD")" -G Ninja -Wno-dev \
        -DCMAKE_MAKE_PROGRAM="$NINJA_M" \
        -DCMAKE_TOOLCHAIN_FILE="$NDK_M/build/cmake/android.toolchain.cmake" \
        -DANDROID_ABI="$ABI" -DANDROID_PLATFORM=android-24 \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_FLAGS="-I$SDL_INC_M" \
        -DBUILD_SHARED_LIBS=ON \
        -DGLFW_BUILD_X11=OFF -DGLFW_BUILD_WAYLAND=OFF \
        -DGLFW_BUILD_DOCS=OFF -DGLFW_BUILD_TESTS=OFF -DGLFW_BUILD_EXAMPLES=OFF \
        -DCMAKE_SHARED_LINKER_FLAGS="$SDL_M" >/dev/null
    echo "=== $ABI：build"
    "$CMAKE_M" --build "$(to_msys_path "$BUILD")" -j "$JOBS" >/dev/null
    OUT_SO="$BUILD/src/libglfw.so"
    [ -f "$OUT_SO" ] || { echo "FAIL $ABI 构建没产出 src/libglfw.so" >&2; return 1; }
    mkdir -p "$LWAND"
    cp -f "$OUT_SO" "$LWAND/libglfw-$ABI.so"
    "$STRIP" --strip-unneeded "$LWAND/libglfw-$ABI.so"
    echo "=== $ABI：闸门"
    GLFW_PACK_ABI="$ABI" GLFW_PACK_CLASS="$CLASS" GLFW_PACK_MACHINE="$MACHINE" \
    GLFW_PACK_SDL="$SDL" GLFW_PACK_TRIPLE="$TRIPLE" GLFW_READELF="$READELF" \
    python3 - "$LWAND/libglfw-$ABI.so" "$SYSROOT" "$EXPORTS_TXT" <<'PY'
import io, os, subprocess, sys
sys.stdout.reconfigure(encoding='utf-8')
so, sysroot, exports_txt = sys.argv[1], sys.argv[2], sys.argv[3]
abi = os.environ["GLFW_PACK_ABI"]; RE = os.environ["GLFW_READELF"]
cls_want, mach_want, triple = os.environ["GLFW_PACK_CLASS"], os.environ["GLFW_PACK_MACHINE"], os.environ["GLFW_PACK_TRIPLE"]
fail = []

def run(*a):
    return subprocess.run([RE] + list(a) + ["-W", so], capture_output=True, text=True).stdout

hdr = run("-h")
got_cls = [l.split(":", 1)[1].strip() for l in hdr.splitlines() if l.strip().startswith("Class:")]
got_mach = [l.split(":", 1)[1].strip() for l in hdr.splitlines() if l.strip().startswith("Machine:")]
soname = [l.split("[", 1)[1].rstrip("] ") for l in run("-d").splitlines() if "SONAME" in l]
print("  1) ELF 类 %s（要 %s）/ Machine %s（要 %s）/ SONAME %s" %
      (got_cls, cls_want, got_mach, mach_want, soname))
if got_cls != [cls_want]:
    fail.append("ELF 类不是 %s" % cls_want)
if not any(mach_want in m for m in got_mach):
    fail.append("e_machine 不是 %s" % mach_want)
if soname != ["libglfw.so"]:
    fail.append("SONAME 不是 libglfw.so：%s" % soname)

dyn = run("-d")
needs = [l.split("[", 1)[1].rstrip("] ") for l in dyn.splitlines() if "NEEDED" in l]
ALLOWED = {"libc.so", "libm.so", "libdl.so", "liblog.so", "libandroid.so",
           "libEGL.so", "libGLESv1_CM.so", "libGLESv2.so", "libSDL3.so"}
bad = [n for n in needs if n not in ALLOWED]
print("  2) NEEDED = %s" % " ".join(needs))
if any(g in n for n in needs for g in ("libc.so.6", "libpthread", "librt.so", "libstdc++", "ld-linux")):
    fail.append("混进 glibc 依赖：%s" % needs)
if bad:
    fail.append("依赖 %s 不在系统库白名单里" % bad)
if "libSDL3.so" not in needs:
    fail.append("没有链 libSDL3.so——后端根本没编进去，这颗库到了安卓上建不出窗口")

def syms(which):
    out = run("--dyn-syms")
    defined, und = set(), set()
    # 列：Num: Value Size Type Bind Vis NDX Name
    for line in out.splitlines():
        f = line.split()
        if len(f) < 8 or f[3] == "SECTION":
            continue
        name = f[7].split("@")[0]
        if f[4] not in ("GLOBAL", "WEAK"):
            continue
        (und if f[6] == "UND" else defined).add(name)
    return defined, und

defined, und = syms("--dyn-syms")
want = set(l.strip() for l in io.open(exports_txt, encoding="utf-8") if l.strip())
missing = sorted(want - defined)
print("  3) 导出 glfw* %d 颗，名单要 %d 颗，缺 %d 颗" %
      (len([n for n in defined if n.startswith("glfw")]), len(want), len(missing)))
for n in missing[:12]:
    print("     缺", n)
if missing:
    fail.append("导出面少了 %d 个 LWJGL 绑定的入口点（`<clinit>` 会抛）：%s" % (len(missing), missing[:6]))

# 未定义符号逐个在「链的那颗 libSDL3.so」+「sysroot 里 DT_NEEDED 那几颗」里找定义。
provided = set()
def collect(path):
    if not os.path.isfile(path):
        return
    out = subprocess.run([RE, "--dyn-syms", "-W", path], capture_output=True, text=True).stdout
    for line in out.splitlines():
        f = line.split()
        if len(f) < 8 or f[3] == "SECTION":
            continue
        if f[4] in ("GLOBAL", "WEAK") and f[6] != "UND":
            provided.add(f[7].split("@")[0])
collect(os.environ["GLFW_PACK_SDL"])
for n in needs:
    if n == "libSDL3.so":
        continue
    # NDK 的平台桩库放在 `<triple>/<api>/` 下面（`<triple>/` 本身只有各 API 目录），
    # 所以我们按 ANDROID_PLATFORM 那一档取；找不到再退回不带 API 的那一层。
    for cand in (os.path.join(sysroot, triple, "24", n), os.path.join(sysroot, triple, n),
                 os.path.join(sysroot, n)):
        if os.path.isfile(cand):
            collect(cand)
            break
    else:
        print("     注：sysroot 里找不到 %s 的桩库，这一颗的符号按来路未知处理" % n)
left = sorted(x for x in und if x not in provided)
print("  4) 未定义符号 %d 颗，链后仍找不到定义 %d 颗" % (len(und), len(left)))
for n in left[:12]:
    print("     悬空", n)
if left:
    fail.append("%d 个符号没有来路（真机上就是 dlopen 失败）：%s" % (len(left), left[:6]))

# 第 5 道看的是只读段里的字面量：`aurora-sdl` 证明版本串那处补丁进了产物，`Aurora SDL:` 是我们
# 后端自己的报错前缀（15 处），证明这颗后端真的被编进来了而不是「补丁打了但源没进列表」。
# 反向那三条是「平台档没关干净」的指纹：版本串里那几个 token 由 `#if defined(_GLFW_X11)` 一类
# 控制，出现就说明 configure 没按预期关档——那种库里混进来的依赖在安卓上根本 dlopen 不动。
blob = io.open(so, "rb").read()
print("  5) 指纹 aurora-sdl=%s Aurora SDL:=%s，反向 X11 GLX/Win32 WGL/Cocoa NSGL=%s/%s/%s" % (
    b"aurora-sdl" in blob, b"Aurora SDL:" in blob,
    b"X11 GLX" in blob, b"Win32 WGL" in blob, b"Cocoa NSGL" in blob))
if b"aurora-sdl" not in blob:
    fail.append("版本串补丁没生效（或者被链接器丢了），这颗库和纯 null 后端分不出来")
if b"Aurora SDL:" not in blob:
    fail.append("产物里没有后端自己的报错前缀，说明 aurora_glfw_sdl.c 没被编进来")
for token in (b"X11 GLX", b"Win32 WGL", b"Cocoa NSGL"):
    if token in blob:
        fail.append("只读段里出现 %r，那一档没关干净" % token)
print("  size = %d B, sha256 = %s" % (os.path.getsize(so), __import__("hashlib").sha256(io.open(so, "rb").read()).hexdigest()))
if fail:
    for f in fail:
        print("FAIL", f)
    sys.exit(4)
print("  闸门通过：libglfw-%s.so" % abi)
PY
}

rc=0
for k in $ABIS; do
    build_one "$k" || rc=1
done
if [ "$rc" -eq 0 ]; then
    echo "完成：$LWAND/libglfw-*.so。下一步 release-apk-abi.sh 的 stem 名单里有 libglfw，装完 APK 再由 glfw_gate 探。"
    echo "边界：这颗库只过了编译门与符号闸门，真机一次画面都没有；Vulkan 档位它接不了（ bundled libSDL3.so 不导出 SDL_GetAndroidNativeWindow）。"
fi
exit $rc
