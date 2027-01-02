#!/usr/bin/env bash
# 把 `scripts/lwjgl-core-pack.sh` 为某个 LWJGL tag 现编的三颗 core 系库打成**组件包**
# `aurora-lwjglcore-<tag>-<abi>.zip`，落进分发站目录，随仓库分发。
#
# 为什么要组件包而不是多塞几份进 APK：`liblwjgl.so` 这个名字只能有一份，而 1.13.2 – 26.2 横跨
# 3.1.6 / 3.2.2 / 3.3.x / 3.4.1 四代 core 布局。逐名实测（对照 = APK 里那份 3.4.3）：
#   3.4.1 比对照多缺 core 4 颗、opengl 0、stb 0；3.3.x 多缺 40–46 core + 6 stb；
#   3.2.2 多缺 93 core + 1 opengl + 6 stb；3.1.6 的 opengl 多缺 1,162 颗。
# 所以按版本 JSON 里 `org.lwjgl:lwjgl` 的那一段现取一份，落进实例的 natives 目录，
# `boot_android` 看到 stamp 就不再让 APK 那份压它一头（启动器侧：`launch::prefetch_android_lwjgl_core`）。
#
# 已产出的档位（2027-01-02，两档 zip 都过了闸门并逐颗回读校验过清单）：
#   3.4.1  arm64-v8a 363,980 B `41b2d2f6…23dad9`，armeabi-v7a 319,381 B `dc33c2ce…81b383`；
#          三颗 strip 后 arm64 为 439,952 / 334,960 / 390,808 B，Java_* 导出 1,919 / 2,236 / 224；
#          逐名复核（对着同 tag 的 jar，判据 = 比 APK 里那份 3.4.3 对照多出来的缺口）三颗都是「多缺 0 颗」。
#   3.3.1  arm64-v8a 326,960 B，armeabi-v7a 273,688 B；Java_* 导出 1,580 / 2,226 / 215，
#          多缺 core 3 颗（`UIO_npreadv2` / `UIO_npwritev2` 要 bionic 没有的 `process_vm_readv`，
#          `WinBase_getLastError` 是 Windows）+ opengl 1 颗（WGL，同一个原因）+ stb 0 颗。
#          这一代一开始也编不过：`org_lwjgl_system_libffi_LibFFI.c` 要 `FFI_REGISTER` / `FFI_VFP`
#          等一批**本架构没有的 ffi_abi 名字**——LWJGL 的合并头把它们写成 `NAME = -1`，上游按架构拆的
#          头里根本没这些名字。`libffi-pack.sh` 现在按两风头现判现补 `-D…=(-1)`（本架构真有的一个不补），
#          1.7.10 往上覆盖 1.19–1.20.2 这一档靠的就是它。
#   3.3.2  334,063 / 281,393 B，导出 1,776 / 2,228 / 215，多缺只剩 Windows 那两颗（同上）。
#   3.3.3  334,656 / 281,937 B，导出 1,792 / 2,228 / 215，多缺同样只有 Windows 那两颗。
#          1.20.5–1.21.5 全在 3.3.3，1.20.3–1.20.4 在 3.3.2，1.19–1.20.2 在 3.3.1，26.1–26.2 在 3.4.1
#          （这几档的 LWJGL 版本串是从 piston-meta 的版本 JSON 里逐条读出来的，不是记的）。
#   3.2.2  arm64-v8a 339,233 B `18c96cd0…428486`，armeabi-v7a 282,671 B `cf582ff1…3a0a75`（2027-01-02）。
#          strip 后三颗 arm64 为 467,104 / 328,896 / 346,504 B，v7a 为 387,276 / 290,732 / 316,300 B，
#          两档 Java_* 导出都是 1,398 / 2,201 / 205。
#          这一代三颗都对着**同 tag 的官方 jar**逐名比过（lwjgl-3.2.2-natives-linux.jar 里
#          liblwjgl.so 550,936 B 导出 1,406 颗；lwjgl-opengl-3.2.2-natives-linux.jar 与
#          lwjgl-stb-3.2.2-natives-linux.jar 里两颗分别 2,201 / 211 颗）：core 少 8 颗，
#          全是 `Java_org_lwjgl_system_jawt_JAWTFunctions_nJAWT_*`——jawt 是把窗口嵌进 AWT 的
#          桌面专有面，上游在 glibc 上把它并进 core，这条线上没有 AWT，本来就不可能出现；
#          opengl 与 stb 逐名 **0 差**（211 而不是闸门里那个 205，因为 stb 还导出非 Java_ 名字）。
#          这一代的三处坎（都已过，脚本里按 tag 现判）：
#          ① 回调机制是 dyncall 而不是 libffi，`org_lwjgl_system_dyncall_*.c` 要 `dyncall.h` 一批头。
#             **头是 vendored 的**（modules/lwjgl/core/src/main/c/dyncall/，授权文本在
#             modules/lwjgl/core/dyncall_license.txt，BSD-2 风），缺的只有实现，由同目录
#             dyncall-pack.sh 现编三颗 .a 静态接进 liblwjgl.so（61 颗入口逐名核过，两档都缺=[无]）。
#          ② `main/c/linux/LinuxLWJGL.h` 引 `X11/X.h`：唯一引它的是 DynamicLinkLoader 那颗生成码，
#             全文零个 Xlib 符号，所以放两颗空壳头（scripts/lwjgl-core-shim/x11/）。
#          ③ 上游还要链 `wrap_memcpy.c`，那是 `.symver old_memcpy,memcpy@GLIBC_2.2.5` 的 glibc 专有招，
#             bionic 没有符号版本表，收了会在运行期变成 "cannot locate symbol memcpy version GLIBC_2.2.5"，
#             所以不收；另外生成码用 fprintf/stderr 却不引 stdio.h（glibc 的 jni.h 顺手带进来），
#             bionic 的 jni.h 是干净的，于是加 `-include stdio.h` 而不是改上游源码。
#          `lwjgl-core-pack.sh` 会数目标文件，所以这类问题是当场失败而不是链出一颗缺几百符号的库。
#          1.15–1.18.2 落在 3.2.1/3.2.2，1.13.2–1.14.4 落在 3.1.6。
#   3.1.6  **还没编出来，卡点与 3.2.2 不是同一个**（2027-01-02 实测）：
#          ① 这一代 core 的源码树里没有 `src/generated/`，整个模块只有 5 颗 .c
#             （common_tools / Callback / MemoryUtil / ThreadLocalUtil / linux/wrap_memcpy），
#             `lwjgl-core-pack.sh` 的源文件名单于是只数到 4 颗；而官方 `lwjgl-3.1.6-natives-linux.jar`
#             里那颗 liblwjgl.so 导出 1,220 颗 Java_*，其中 1,037 颗是 `org_lwjgl_system_JNI_*`。
#             那一批是上游 build 时用 `src/main/kotlin/core/**/templates/*.kt` 现生成的，release 包里没有，
#             所以要么把 3.1.6 那个年代的实现生成器跑起来，要么照官方导出表自己生成这颗 JNI 面。
#          ② `common_tools.c` / `org_lwjgl_system_ThreadLocalUtil.c` 引 `<jvmti.h>`，NDK 30 的 sysroot
#             里只有 jni.h、没有 jvmti.h（整棵 NDK find 零命中）。宿主 JDK 的 include 目录里有这颗头，
#             补个 `-I` 就编得过；但运行期它要 `GetEnv(JVMTI_VERSION_1_2)` 拿接口指针，
#             进程内 JVM 那边还没验过这条能不能回真。
#
# 三道闸门（任一不过就不产出，不给半成品）：
#   1. ELF 类与 e_machine 对得上这档 ABI；
#   2. DT_NEEDED 里没有 glibc soname，且每一项都在系统库白名单里；
#   3. 按前缀点名的导出面在（core 的 `Java_org_lwjgl_system_JNI_` / `MemoryUtil_`、opengl 的
#      `Java_org_lwjgl_opengl_GL`、stb 的 `STBImageWrite_`），外加每颗的下限符号数——
#      闸门 3 拦的是「源文件名单变了导致整块没编」，不是卡版本升级。前缀而不是逐名：LWJGL 的生成码
#      是带 `__签名` 的 JNI 长名，方法名还带 `n` 前缀（`Java_org_lwjgl_opengl_GL11C_nglGetStringi__IJ`），
#      而且 3.3 起根本没有 `GL10.c`（两档实测都是 220 颗 `GL1xC_n*`），逐名点死只会假报警。
#
# 用法：
#   NDK=/path/to/ndk bash scripts/lwjgl-core-zip-pack.sh <tag> <lwjgl-core-pack.sh 的输出目录> [目标目录]
# 环境变量：
#   NDK               NDK 根目录（取 llvm-readelf / llvm-strip）
#   LWJGL_LICENSE     上游 LICENSE.md 路径；不设就按 LWJGL_SRC_TREE 或几个常见落点找，找不到就退出
#   LWJGL_SRC_TREE    源码树根（默认 /c/aurora-android/dl/lwjgl3-<tag>/lwjgl3-<tag>）
#   ZIP_STAMP         zip 条目时间（UTC，`%Y-%m-%dT%H:%M:%S`）；不设取当前时刻
set -euo pipefail

TAG="${1:?用法: lwjgl-core-zip-pack.sh <lwjgl-tag> <build-out-dir> [目标目录]}"
BUILD="${2:?需要 lwjgl-core-pack.sh 的输出目录（里面是 liblwjgl-<abi>.so 那三颗）}"
: "${NDK:?需要先 export NDK=<ndk 根目录>}"

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="${3:-$REPO/server/distribution-site/download/runtimes/android}"
HOST="$(uname -s | tr 'A-Z' 'a-z')"
case "$HOST" in
    mingw*|msys*|windows*) HOSTBIN="windows-x86_64" ;;
    linux)                 HOSTBIN="linux-x86_64" ;;
    darwin)                HOSTBIN="darwin-x86_64" ;;
    *) echo "不认识的宿主系统 $HOST" >&2; exit 1 ;;
esac
BIN="$NDK/toolchains/llvm/prebuilt/$HOSTBIN/bin"
READELF="$BIN/llvm-readelf.exe"
[ -x "$READELF" ] || READELF="$BIN/llvm-readelf"
STRIP="$BIN/llvm-strip.exe"
[ -x "$STRIP" ] || STRIP="$BIN/llvm-strip"

# 上游 BSD-3-Clause 的再分发要求：包里带 LICENSE 原文（gl4es 组件包同一条做法）。
LICENSE="${LWJGL_LICENSE:-}"
if [ -z "$LICENSE" ]; then
    for cand in \
        "${LWJGL_SRC_TREE:-/c/aurora-android/dl/lwjgl3-$TAG/lwjgl3-$TAG}/LICENSE.md" \
        "/c/aurora-android/dl/lwjgl3-$TAG/lwjgl3-$TAG/LICENSE.md" \
        "$BUILD/../lwjgl3-$TAG/LICENSE.md"; do
        [ -f "$cand" ] && { LICENSE="$cand"; break; }
    done
fi
[ -n "$LICENSE" ] && [ -f "$LICENSE" ] || { echo "找不到 LWJGL 上游 LICENSE.md，许可证不能凭空省" >&2; exit 2; }
grep -q "Lightweight Java Game Library" "$LICENSE" || { echo "$LICENSE 不像 LWJGL 的许可证" >&2; exit 2; }

SYSTEM_LIBS='libc.so libm.so libdl.so liblog.so'
# 每颗的下限是「这一代至少要有多少 Java_* 导出」的粗闸，不是逐名清单：逐名对账要 jar，
# 归 `lwjgl-core-pack.sh` 之后的 face check 管（结论写在文件头）。数字取自 3.4.1 实测值往回退一档，
# 目的是拦住「某个源文件名单没匹配上、整块没编」这类事，而不是卡版本升级。
# core 的下限按代分：3.3 起 core 里多了 `org.lwjgl.system.libffi` 那批绑定，导出面明显更宽；
# 3.2.x / 3.1.6 这一代官方 linux 成品实测 1,406 颗（lwjgl-3.2.2-natives-linux.jar，550,936 B），
# 我们对同 tag 编出来 1,398 颗（差的是 8 颗 jawt，见文件头），所以这代退到 1,300。
MIN_OPENGL=1800
MIN_STB=150
case "$TAG" in
    3.1.*|3.2.*) MIN_CORE=1300 ;;
    *)           MIN_CORE=1500 ;;
esac

for abi in arm64-v8a armeabi-v7a; do
    case "$abi" in
        arm64-v8a)   CLASS="ELF64"; MACHINE="AArch64" ;;
        armeabi-v7a) CLASS="ELF32"; MACHINE="ARM" ;;
    esac
    STAGE="$(mktemp -d)"
    trap 'rm -rf "$STAGE"' EXIT
    echo "== $abi：从 $BUILD 取三颗"
    for pair in "liblwjgl:lwjgl" "liblwjgl_opengl:lwjgl-opengl" "liblwjgl_stb:lwjgl-stb"; do
        stem="${pair%%:*}"
        src="$BUILD/$stem-$abi.so"
        [ -f "$src" ] || { echo "缺 $src（先跑 lwjgl-core-pack.sh LwjglTag=$TAG）" >&2; exit 2; }
        cp "$src" "$STAGE/$stem.so"
        "$STRIP" --strip-unneeded "$STAGE/$stem.so"
        got_class="$("$READELF" -h "$STAGE/$stem.so" | sed -n 's/^  *Class: *//p')"
        got_machine="$("$READELF" -h "$STAGE/$stem.so" | sed -n 's/^  *Machine: *//p')"
        [ "$got_class" = "$CLASS" ] || { echo "  $stem 的 ELF 类是 $got_class，不是 $CLASS" >&2; exit 4; }
        [ "$got_machine" = "$MACHINE" ] || { echo "  $stem 的 e_machine 是 $got_machine，不是 $MACHINE" >&2; exit 4; }
        for need in $("$READELF" -d "$STAGE/$stem.so" | sed -n 's/.*NEEDED.*\[\(.*\)\]/\1/p'); do
            case "$need" in
                libc.so.6|libpthread*|librt.so*|libstdc++*|ld-linux*)
                    echo "  $stem 有 glibc 依赖：$need" >&2; exit 4 ;;
            esac
            case " $SYSTEM_LIBS " in *" $need "*) ;; *)
                echo "  $stem 依赖 $need 不在系统库白名单里" >&2; exit 4 ;;
            esac
        done
        count="$("$READELF" --dyn-syms -W "$STAGE/$stem.so" | awk '$5=="GLOBAL" && $7!="UND"{print $8}' | grep -c '^Java_' || true)"
        min="$MIN_CORE"
        [ "$stem" = liblwjgl_opengl ] && min="$MIN_OPENGL"
        [ "$stem" = liblwjgl_stb ] && min="$MIN_STB"
        [ "$count" -ge "$min" ] || { echo "  $stem 只有 $count 个 Java_* 导出，下限 $min" >&2; exit 5; }
        echo "  ok $stem.so Java_*=$count（下限 $min）$(stat -c%s "$STAGE/$stem.so") B"
    done
    # 点名几片真正在调用路径上的导出面。注意 LWJGL 的生成码是 JNI **长名**（带 `__参数签名`），
    # 且方法名前面有 `n`（`nGL10 nglGetString…` → `Java_org_lwjgl_opengl_GL10_nglGetString__J`），
    # 所以只能按前缀数，逐名点死会在下一次上游改签名时假报警。
    mustp() { # mustp <so> <前缀> <下限>
        local n
        n="$("$READELF" --dyn-syms -W "$STAGE/$1" | awk '{print $8}' | grep -c "^$2" || true)"
        [ "$n" -ge "$3" ] || { echo "  $1 里 $2* 只有 $n 颗，下限 $3" >&2; exit 5; }
        echo "  ok $1：$2* = $n"
    }
    mustp liblwjgl.so Java_org_lwjgl_system_JNI_ 100
    # `MemoryUtil` 在 3.4.1 只暴露 `nmemSize` 一颗（更早的世代也是），下限取 1，图的是「这块没整个丢掉」。
    mustp liblwjgl.so Java_org_lwjgl_system_MemoryUtil_ 1
    mustp liblwjgl_opengl.so Java_org_lwjgl_opengl_GL 1000
    mustp liblwjgl_stb.so Java_org_lwjgl_stb_STBImageWrite_ 5
    cp "$LICENSE" "$STAGE/LICENSE.lwjgl"

    mkdir -p "$DEST"
    python3 - "$STAGE" "$abi" "$TAG" "$DEST" "${ZIP_STAMP:-$(date -u +%Y-%m-%dT%H:%M:%S)}" <<'PY'
import hashlib, json, os, sys, zipfile
stage, abi, tag, out, stamp = sys.argv[1:6]
# 清单沿用组件包的形状（abi + files[name,size,sha256]），启动器那套逐颗校验直接复用。
names = sorted(n for n in os.listdir(stage) if n.endswith('.so') or n == 'LICENSE.lwjgl')
files = []
for n in names:
    blob = open(os.path.join(stage, n), 'rb').read()
    files.append({'name': n, 'size': len(blob), 'sha256': hashlib.sha256(blob).hexdigest()})
manifest = {'abi': abi, 'component': 'lwjglcore-' + tag, 'lwjgl': tag, 'files': files}
year, month, day = int(stamp[0:4]), int(stamp[5:7]), int(stamp[8:10])
hour, minute, second = int(stamp[11:13]), int(stamp[14:16]), int(stamp[17:19])
date_time = (year, month, day, hour, minute, second)
def put(z, name, blob):
    info = zipfile.ZipInfo(name, date_time=date_time)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = 0o644 << 16
    z.writestr(info, blob)
zip_path = os.path.join(out, 'aurora-lwjglcore-%s-%s.zip' % (tag, abi))
with zipfile.ZipFile(zip_path, 'w') as z:
    for entry in files:
        put(z, entry['name'], open(os.path.join(stage, entry['name']), 'rb').read())
    put(z, 'manifest.json', json.dumps(manifest, ensure_ascii=False, indent=1).encode('utf-8'))
for entry in files:
    print('   ', entry['name'], entry['size'], entry['sha256'][:16])
print('  -> %s (%d B)' % (os.path.basename(zip_path), os.path.getsize(zip_path)))
PY
    rm -rf "$STAGE"
done
