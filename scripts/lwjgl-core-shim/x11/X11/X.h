/*
 * Aurora Launcher：给 bionic 交叉编译用的空壳头，不是 X11 的一部分。
 *
 * LWJGL 3.2.x / 3.1.6 的 modules/lwjgl/core/src/main/c/linux/LinuxLWJGL.h 无条件
 * 引了 <X11/X.h> 与 <X11/Xlib.h>，但整棵 core 里唯一引 LinuxLWJGL.h 的生成码是
 * org_lwjgl_system_linux_DynamicLinkLoader.c，它只碰 dlfcn 那几个符号，一个 Xlib
 * 类型都没用到（Display/Window/Atom/VisualInfo/Bool/Status 在 generated/c 里全文零命中）。
 * Android 上也不该有真的 Xlib 头：Termux 的 libX11 是可选运行时，把它当编译依赖会让
 * liblwjgl.so 在没装 X11 的机器上白担一份风险。
 *
 * 所以这里放两颗空文件，只为让那两行 #include 有落点；编译行走 -I 指向本目录的父级
 * （见 scripts/lwjgl-core-pack.sh 里的 X11_STUB_INC）。将来若真引到 Xlib 符号，
 * 这个壳会让编译在第一时间报未定义，比静默链上一份系统 libX11 好。
 */
#pragma once
