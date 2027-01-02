// 上游 GLFW 3.5.1 只为 bionic 编（不开 X11/Wayland/Win32/Cocoa）时不会导出、但 LWJGL 的绑定表里
// 确实存在的那 29 个入口点。
//
// 名单不是猜的：glfw-exports.txt 钉着六份 lwjgl-glfw jar（3.1.6 / 3.2.2 / 3.3.1 / 3.3.2 / 3.3.3 / 3.4.1）
// 的 `glfw*` 并集 160 个，构建脚本逐名核对「并集 ⊆ 产物导出表」，少一个就 exit，不出半成品。
// 为什么必须一个不少：`org.lwjgl.glfw.GLFW` 在 `<clinit>` 里一次性解析本代的全部函数指针
// （3.3.1 是 117 个、3.4.1 是 125 个），少一个就是 `<clinit>` 抛，游戏连栈都看不到。
//
// 这 29 个分三类，每类都能说出「为什么在这儿」：
//   1) 原生句柄获取器（glfwGetWin32*/Cocoa*/X11*/GLX*/Wayland*/WGL/NSGL + glfwAttachWin32Window，21 个）：
//      上游把这几颗放在 `#if defined(_GLFW_WIN32)` 之类的门里，我们那一版这些门全是关的，所以库里没有。
//      LWJGL 侧却是无条件绑定的（GLFWNativeWin32 / GLFWNativeCocoa / GLFWNativeX11 / GLFWNativeGLX /
//      GLFWNativeWayland 这几个类的 `<clinit>` 各绑自己那一批），MC 1.16.5–1.21.11 都引用了
//      GLFWNativeCocoa。我们要的只是「名字解析得出来」：在安卓上没有任何 Win32/X11/Wayland 对象可交，
//      所以一律回空，调用方拿到 NULL/0 是自己的边界，不是我们的崩溃。
//   2) IME / preedit（glfwGet/SetPreeditCursorRectangle、glfwGetPreeditCandidate、glfwResetPreeditText、
//      glfwSet{Preedit,IMEStatus,PreeditCandidate}Callback，7 个）：只在 lwjgl-glfw 3.4.1（26.1/26.2 那代）
//      的绑定表里出现，上游 3.5.1 的头文件里也没有这几个名字。参数表是从那颗 jar 的字节码
//      （`javap -p` 的 native 方法描述符）读的，不是照名字猜的。回调那四颗按 GLFW 的约定回「上一次的
//      回调」，我们没设过，就是 NULL。
//   3) glfwFreeCallbacks（`Callbacks` 类）：MC 每次重设回调前会调它释放上一次那份。我们这边回调存储
//      沿上游的普通路径，没有额外分配，所以 no-op 就是正确答案，不是「先糊过去」。

// GLFW_INCLUDE_NONE：这些桩只要 GLFW 的类型和 GLFWAPI，不需要 <GL/gl.h>——安卓的 NDK sysroot
// 里没有那颗头（上游自己的 .c 走 internal.h，那里在引 glfw3.h 之前就把这个宏定义好了）。
#define GLFW_INCLUDE_NONE
#include <GLFW/glfw3.h>

// 类型按各平台原本的宽度和「返回一个指针」这两条写；不引 glfw3native.h 是因为那颗要拉 windows.h /
// X11/Xlib.h 这些安卓上没有的东西。C 符号没有名字修饰，所以只要名字和 ABI 宽度对得上就行。

//////////////////////////////////////////////////////////////////////////
//////                  原生句柄获取器（一律回空）                  //////
//////////////////////////////////////////////////////////////////////////

GLFWAPI const char* glfwGetWin32Adapter(GLFWmonitor* monitor)
{
    (void) monitor;
    return NULL;
}

GLFWAPI const char* glfwGetWin32Monitor(GLFWmonitor* monitor)
{
    (void) monitor;
    return NULL;
}

GLFWAPI void* glfwGetWin32Window(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI GLFWwindow* glfwAttachWin32Window(void* handle, GLFWwindow* share)
{
    (void) handle;
    (void) share;
    return NULL;
}

GLFWAPI void* glfwGetWGLContext(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI int glfwGetCocoaMonitor(GLFWmonitor* monitor)
{
    (void) monitor;
    return 0;
}

GLFWAPI void* glfwGetCocoaWindow(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI void* glfwGetCocoaView(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI void* glfwGetNSGLContext(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI void* glfwGetX11Display(void)
{
    return NULL;
}

GLFWAPI unsigned long glfwGetX11Adapter(GLFWmonitor* monitor)
{
    (void) monitor;
    return 0;
}

GLFWAPI unsigned long glfwGetX11Monitor(GLFWmonitor* monitor)
{
    (void) monitor;
    return 0;
}

GLFWAPI unsigned long glfwGetX11Window(GLFWwindow* window)
{
    (void) window;
    return 0;
}

GLFWAPI const char* glfwGetX11SelectionString(void)
{
    return NULL;
}

GLFWAPI void glfwSetX11SelectionString(const char* string)
{
    (void) string;
}

GLFWAPI void* glfwGetGLXContext(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI void* glfwGetGLXWindow(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

GLFWAPI int glfwGetGLXFBConfig(GLFWwindow* window, void** config)
{
    (void) window;
    if (config)
        *config = NULL;
    return 0;
}

GLFWAPI void* glfwGetWaylandDisplay(void)
{
    return NULL;
}

GLFWAPI void* glfwGetWaylandMonitor(GLFWmonitor* monitor)
{
    (void) monitor;
    return NULL;
}

GLFWAPI void* glfwGetWaylandWindow(GLFWwindow* window)
{
    (void) window;
    return NULL;
}

//////////////////////////////////////////////////////////////////////////
//////                     IME / preedit（3.4.1 代）                //////
//////////////////////////////////////////////////////////////////////////

// 参数表来自 lwjgl-glfw-3.4.1.jar 的 native 方法描述符：
//   void nglfwGetPreeditCursorRectangle(long, long, long, long, long)  -> 四个出参指针
//   void glfwSetPreeditCursorRectangle(long, int, int, int, int)
//   void glfwResetPreeditText(long)
//   long nglfwGetPreeditCandidate(long, int, long)                     -> 返回指针，第三个是出参
//   long nglfwSetPreeditCallback(long, long) -> 返回上一个回调
//   long nglfwSetIMEStatusCallback(long, long)
//   long nglfwSetPreeditCandidateCallback(long, long)
// 安卓这边输入法由 SDL 的 TEXT_INPUT / TEXT_EDITING 事件承担（见 aurora_glfw_sdl.c），GLFW 这套
// preedit 查询没有可回的东西：出参写 0、指针回 NULL，等于「没有候选、没有光标矩形」。

GLFWAPI void glfwGetPreeditCursorRectangle(GLFWwindow* window,
                                           int* x, int* y, int* width, int* height)
{
    (void) window;
    if (x)
        *x = 0;
    if (y)
        *y = 0;
    if (width)
        *width = 0;
    if (height)
        *height = 0;
}

GLFWAPI void glfwSetPreeditCursorRectangle(GLFWwindow* window,
                                           int x, int y, int width, int height)
{
    (void) window;
    (void) x;
    (void) y;
    (void) width;
    (void) height;
}

GLFWAPI void glfwResetPreeditText(GLFWwindow* window)
{
    (void) window;
}

GLFWAPI const char* glfwGetPreeditCandidate(GLFWwindow* window, int index, int* length)
{
    (void) window;
    (void) index;
    if (length)
        *length = 0;
    return NULL;
}

// 这四颗按上游那批 glfwSet*Callback 的形状返回「上一次设的回调」。我们一次都没设过，所以是 NULL。
GLFWAPI void* glfwSetPreeditCallback(GLFWwindow* window, void* callback)
{
    (void) window;
    (void) callback;
    return NULL;
}

GLFWAPI void* glfwSetIMEStatusCallback(GLFWwindow* window, void* callback)
{
    (void) window;
    (void) callback;
    return NULL;
}

GLFWAPI void* glfwSetPreeditCandidateCallback(GLFWwindow* window, void* callback)
{
    (void) window;
    (void) callback;
    return NULL;
}

//////////////////////////////////////////////////////////////////////////
//////                          回调释放                            //////
//////////////////////////////////////////////////////////////////////////

GLFWAPI void glfwFreeCallbacks(GLFWwindow* window)
{
    (void) window;
}
