#!/usr/bin/env python3
"""把 OpenJDK 8 的安卓移植包（tar.xz）转成 Aurora 安卓运行层 zip。

Java 8 与 17/21/25 不是一条来源：Termux 没有 8 的包，所以 17 那条 `jre-pack.py`
（Packages.gz → deb → data.tar.xz）在这里完全用不上。这里吃的是上游已经做好的
bionic 移植产物（Amethyst 的 `angelauramc-openjdk-build` release，`download_jre8`
那批 `jre8-android-<arch>.tar.xz`），只重打包成我们自己的目录形状：

    java/release              JDK 自己的 release 文件（App 按它认大版本与 OS_ARCH）
    java/bin/java             留作 java.home 的占位（我们是 dlopen，不 exec 它）
    java/lib/rt.jar           JDK 8 的 boot class path 全靠 rt.jar，没有 jimage
    java/lib/aarch64/...      原生库**保持包里的原样**，见下

为什么不拍平成 Termux 那种 `java/lib/server/libjvm.so`：JDK 8 的 HotSpot 用
`os::get_library_location()` 从 libjvm.so 自己的路径反推 `java.home`，再按
`<java.home>/lib/<OS_ARCH>/` 找 `libjava.so`、`libverify.so` 这些启动期原生库。
把目录挪平确实能少改一处 App 代码，但换来的是一个只在真机上才暴露的
「JVM 起来了但少一半原生库」的坑，所以宁可让 App 侧去找布局。

闸门：这个脚本对每个 `.so` 做纯字节筛查，判不过就直接失败退出——半截的、错 ABI 的、
或者其实是 glibc 版（那种在安卓上的症状是 dlopen 报 `library "libc.so.6" not found`）
的包都不许进分发站。筛查只看字节，不依赖 readelf，所以能在任何一台机器上跑。
"""
import hashlib
import io
import json
import os
import posixpath
import struct
import sys
import tarfile
import zipfile

# 我们要收的两档 ABI。键是 tar 包名里的档位；元组是（索引里的 abi，tar 里的 OS_ARCH，ELF 位宽）。
# 注意 32 位那档两个名字不一样：我们的索引按安卓 ABI 叫 `arm`，JDK 8 的 release 文件按
# HotSpot 的口径写 `aarch32`——App 侧的架构核对必须认这两个写法是同一档。
TARGETS = {
    "arm64": ("aarch64", "aarch64", 64),
    "arm": ("arm", "aarch32", 32),
}
DROP_PREFIX = ("./man/", "./man", "./include/", "./demo/")
# 只在这些名字出现在**真实依赖表**里时才判 glibc。bionic 的写法是裸 soname
# （`libc.so` / `libdl.so` / `libm.so`），glibc 一律带 ABI 版本号。
GlibcSones = {
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "libstdc++.so.6",
    "ld-linux-aarch64.so.1",
    "ld-linux-armhf.so.3",
    "ld-linux.so.3",
}
# 符号版本节点是纯字符串比对：bionic 产物里一个 `GLIBC_` 节点都不该有（readelf -V 实测为零）。
GlibcMarks = (b"GLIBC_",)
# bin/java 的程序头必须指向安卓自己的 linker，这是最硬的一条判据。
Interp = {64: b"/system/bin/linker64", 32: b"/system/bin/linker"}


def load_segments(blob, bits):
    """PT_LOAD 列表 [(vaddr, offset, filesz)]，用来把虚拟地址换算成文件偏移。"""
    out = []
    if bits == 64:
        e_phoff = struct.unpack_from("<Q", blob, 0x20)[0]
        e_phentsize = struct.unpack_from("<H", blob, 0x36)[0]
        e_phnum = struct.unpack_from("<H", blob, 0x38)[0]
        for i in range(e_phnum):
            base = e_phoff + i * e_phentsize
            if struct.unpack_from("<I", blob, base)[0] != 1:  # PT_LOAD
                continue
            p_offset = struct.unpack_from("<Q", blob, base + 8)[0]
            p_vaddr = struct.unpack_from("<Q", blob, base + 16)[0]
            p_filesz = struct.unpack_from("<Q", blob, base + 32)[0]
            out.append((p_vaddr, p_offset, p_filesz))
    else:
        e_phoff = struct.unpack_from("<I", blob, 0x1C)[0]
        e_phentsize = struct.unpack_from("<H", blob, 0x2A)[0]
        e_phnum = struct.unpack_from("<H", blob, 0x2C)[0]
        for i in range(e_phnum):
            base = e_phoff + i * e_phentsize
            if struct.unpack_from("<I", blob, base)[0] != 1:
                continue
            p_offset = struct.unpack_from("<I", blob, base + 4)[0]
            p_vaddr = struct.unpack_from("<I", blob, base + 8)[0]
            p_filesz = struct.unpack_from("<I", blob, base + 16)[0]
            out.append((p_vaddr, p_offset, p_filesz))
    return out


def vaddr_to_off(segments, addr):
    for vaddr, offset, filesz in segments:
        if vaddr <= addr < vaddr + filesz:
            return offset + (addr - vaddr)
    return None


def dynamic_entries(blob, bits):
    """解析 PT_DYNAMIC，返回 [(tag, value)]；没有动态段就返回空。"""
    if bits == 64:
        e_phoff = struct.unpack_from("<Q", blob, 0x20)[0]
        e_phentsize = struct.unpack_from("<H", blob, 0x36)[0]
        e_phnum = struct.unpack_from("<H", blob, 0x38)[0]
    else:
        e_phoff = struct.unpack_from("<I", blob, 0x1C)[0]
        e_phentsize = struct.unpack_from("<H", blob, 0x2A)[0]
        e_phnum = struct.unpack_from("<H", blob, 0x2C)[0]
    dynamic = None
    for i in range(e_phnum):
        base = e_phoff + i * e_phentsize
        if struct.unpack_from("<I", blob, base)[0] != 2:  # PT_DYNAMIC
            continue
        if bits == 64:
            dynamic = (
                struct.unpack_from("<Q", blob, base + 8)[0],
                struct.unpack_from("<Q", blob, base + 32)[0],
            )
        else:
            dynamic = (
                struct.unpack_from("<I", blob, base + 4)[0],
                struct.unpack_from("<I", blob, base + 16)[0],
            )
        break
    if dynamic is None:
        return []
    start, size = dynamic
    step = 16 if bits == 64 else 8
    out = []
    pos = start
    while pos + step <= start + size:
        if bits == 64:
            tag = struct.unpack_from("<q", blob, pos)[0]
            value = struct.unpack_from("<Q", blob, pos + 8)[0]
        else:
            tag = struct.unpack_from("<i", blob, pos)[0]
            value = struct.unpack_from("<I", blob, pos + 4)[0]
        pos += step
        if tag == 0:  # DT_NULL
            break
        out.append((tag, value))
    return out


def needed_of(blob, bits):
    """这颗 ELF 真正声明的动态依赖（DT_NEEDED 指向 .dynstr 的偏移）。"""
    entries = dynamic_entries(blob, bits)
    strtab = None
    for tag, value in entries:
        if tag == 5:  # DT_STRTAB 给的是虚拟地址
            strtab = value
            break
    if strtab is None:
        return None
    segments = load_segments(blob, bits)
    base = vaddr_to_off(segments, strtab)
    if base is None:
        return None
    names = []
    for tag, value in entries:
        if tag != 1:  # DT_NEEDED
            continue
        start = base + value
        end = blob.find(b"\x00", start)
        if end < 0:
            continue
        names.append(blob[start:end].decode("utf-8", "replace"))
    return names


def log(msg):
    print(msg, flush=True)


def elf_class_machine(blob):
    """从 ELF 头里读 (class, machine)；不是 ELF 就返回 None。"""
    if len(blob) < 20 or blob[:4] != b"\x7fELF":
        return None
    ei_class = blob[4]
    e_machine = struct.unpack_from("<H", blob, 18)[0]
    return ei_class, e_machine


def screen_so(name, blob, bits, deps):
    """逐个原生库的硬检查。返回错误列表，空列表即通过；`deps` 收集依赖并集用于回执。"""
    problems = []
    head = elf_class_machine(blob)
    if head is None:
        return [f"{name} 不是 ELF"]
    ei_class, machine = head
    want_class = 2 if bits == 64 else 1
    # EM_AARCH64 = 183，EM_ARM = 40。装错档位在 dlopen 那边只会说
    # "invalid ELF header"，所以这里必须点名是哪一颗库、哪个架构。
    want_machine = 183 if bits == 64 else 40
    if ei_class != want_class:
        problems.append(f"{name} ELFCLASS={ei_class}，本机这档要 {want_class}")
    if machine != want_machine:
        problems.append(f"{name} e_machine={machine}，本机这档要 {want_machine}")
    needed = needed_of(blob, bits)
    if needed is None:
        return problems + [f"{name} 解析不出动态依赖表（DT_NEEDED），不敢放行"]
    deps.update(needed)
    for soname in needed:
        if soname in GlibcSones:
            problems.append(f"{name} 依赖 {soname}，那是 glibc 的写法，安卓上没有")
    if "libc.so" not in needed:
        problems.append(f"{name} 的依赖里没有 bionic 的 libc.so，实际是 {needed}")
    for mark in GlibcMarks:
        if mark in blob:
            problems.append(f"{name} 里有 {mark.decode()} 符号版本节点（glibc 才有）")
    return problems


def screen_interp(name, blob, bits):
    """`bin/java` 的 PT_INTERP 必须是 /system/bin/linker[64]。"""
    want = Interp[bits]
    idx = blob.find(want + b"\x00")
    if idx < 0:
        return [f"{name} 的 .interp 里没有 {want.decode()}——这不是安卓上能直接跑的产物"]
    return []


def release_fields(text):
    out = {}
    for line in text.splitlines():
        if "=" not in line:
            continue
        key, _, value = line.partition("=")
        out[key.strip()] = value.strip().strip('"')
    return out


def pack(src, abi, os_arch, bits, out_zip):
    with tarfile.open(src, mode="r:xz") as tf:
        members = [m for m in tf.getmembers() if m.isfile() or m.issym()]
        skipped = [m.name for m in members if m.name.startswith(DROP_PREFIX)]
        keep = [m for m in members if not m.name.startswith(DROP_PREFIX)]
        problems = []
        deps = set()
        release = None
        syms = {}
        contents = {}
        for m in keep:
            if m.issym():
                syms[m.name] = m.linkname
                continue
            handle = tf.extractfile(m)
            if handle is None:
                continue
            with handle:
                blob = handle.read()
            rel = m.name[2:] if m.name.startswith("./") else m.name
            contents[rel] = (blob, m.mode)
            if rel == "release":
                release = release_fields(blob.decode("utf-8", "replace"))
            elif rel.endswith(".so"):
                problems.extend(screen_so(rel, blob, bits, deps))
            elif rel == "bin/java":
                problems.extend(screen_interp(rel, blob, bits))
    if problems:
        raise SystemExit("原生库闸门没过：\n  " + "\n  ".join(problems))
    if not release:
        raise SystemExit(f"{src} 里没有 release 文件，无法确认这是哪一版 JDK")
    log(f"  依赖并集（{len(deps)} 个 soname）：{' '.join(sorted(deps))}")
    major = release.get("JAVA_VERSION", "")
    if release.get("OS_ARCH") != os_arch:
        raise SystemExit(
            f"{src} 的 OS_ARCH={release.get('OS_ARCH')}，和要打的 {os_arch} 档不符"
        )
    if not major.startswith("1.8"):
        raise SystemExit(f"{src} 的 JAVA_VERSION={major}，不是 Java 8，别往 jre8 的位上放")
    if "lib/rt.jar" not in contents:
        raise SystemExit(f"{src} 里没有 lib/rt.jar，JDK 8 离了它起不来")

    # symlink 只在包里出现过一次（libjsig.so -> ../libjsig.so），实体化成正文，
    # 免得 zip 的软链语义在安卓解包侧变成一句"解出来是个 0 字节文件"。
    for name, target in syms.items():
        rel = name[2:] if name.startswith("./") else name
        base = posixpath.dirname(rel)
        real = posixpath.normpath(posixpath.join(base, target))
        if real not in contents:
            raise SystemExit(f"{src} 里的软链 {rel} 指向 {real}，但包里没有那个文件")
        contents[rel] = (contents[real][0], 0o644)

    os.makedirs(os.path.dirname(out_zip) or ".", exist_ok=True)
    total = 0
    # `compresslevel` 是 3.7 才有的形参，45 上只有 3.6.8，直接传会让打包跑到最后一步才炸。
    zip_kwargs = {"compresslevel": 9} if sys.version_info >= (3, 7) else {}
    with zipfile.ZipFile(
        out_zip, "w", zipfile.ZIP_DEFLATED, **zip_kwargs
    ) as zf:
        for rel, (blob, mode) in sorted(contents.items()):
            # 原生库和 bin 下的东西要能执行；JDK 的 0444/0644 一律按这个口径抬一下。
            if rel.startswith(("lib/", "bin/")) and rel.endswith((".so", "java", "jexec")):
                mode = 0o755
            info = zipfile.ZipInfo("java/" + rel, date_time=(2000, 1, 1, 0, 0, 0))
            info.external_attr = (mode & 0xFFFF) << 16
            info.create_system = 3
            # `ZipFile(..., ZIP_DEFLATED)` 那个默认值只作用于 `write()`；手写的 ZipInfo 自带
            # `compress_type = ZIP_STORED`，不显式设就是整包不压缩（实测第一版 102 MB 全是原文）。
            info.compress_type = zipfile.ZIP_DEFLATED
            zf.writestr(info, blob)
            total += 1
    with open(out_zip, "rb") as fh:
        raw = fh.read()
    digest256 = hashlib.sha256(raw).hexdigest()
    digest512 = hashlib.sha512(raw).hexdigest()
    return {
        "abi": abi,
        "java": 8,
        "javaVersion": major,
        "zip": os.path.basename(out_zip),
        "bytes": len(raw),
        "sha256": digest256,
        "sha512": digest512,
        "files": total,
    }, len(skipped)


def main():
    if len(sys.argv) < 2:
        raise SystemExit(
            "用法：jre8-pack.py <tar.xz 所在目录> [输出目录]\n"
            "  目录里要有 jre8-android-arm64.tar.xz 与 jre8-android-arm.tar.xz"
        )
    src_dir = sys.argv[1]
    out_dir = sys.argv[2] if len(sys.argv) > 2 else src_dir
    entries = []
    for tag, (abi, os_arch, bits) in TARGETS.items():
        src = os.path.join(src_dir, f"jre8-android-{tag}.tar.xz")
        if not os.path.exists(src):
            log(f"跳过 {src}（不存在）")
            continue
        out_zip = os.path.join(out_dir, f"aurora-android-jre-8-{abi}.zip")
        entry, dropped = pack(src, abi, os_arch, bits, out_zip)
        log(f"OK {abi}（包内 OS_ARCH={os_arch}）-> {out_zip} {entry['bytes']} B（丢掉 {dropped} 个 man 文件）")
        log(f"   sha256 {entry['sha256']}")
        entries.append(entry)
    if not entries:
        raise SystemExit("一个包都没打出来")
    log(json.dumps(entries, ensure_ascii=False, indent=2))
    sink = os.environ.get("AURORA_JRE8_OUT_JSON")
    if sink:
        with io.open(sink, "w", encoding="utf-8") as fh:
            json.dump(entries, fh, ensure_ascii=False, indent=2)
        log(f"索引条目已写到 {sink}")


if __name__ == "__main__":
    sys.exit(main())
