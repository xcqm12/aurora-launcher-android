// SDL3 scancode -> GLFW null 后端的 `GLFW_NULL_SC_*` 码，逐条 case，给 aurora_glfw_sdl.c 里的
// sdlScancodeToNull 用。这张表不是手抄的：两边都从各自头文件的名字配对生成（SDL 侧 253 个带值的
// SDL_SCANCODE_*，GLFW 侧 120 个 GLFW_NULL_SC_*，配上下面这份别名——SDL 叫 RETURN/EQUALS/LCTRL/LGUI，
// GLFW 叫 ENTER/EQUAL/LEFT_CONTROL/LEFT_SUPER）。生成脚本见 scripts/glfw-pack.sh 的注释。
// 配对结果：119 对，GLFW 那 120 个码里只有 F25 在 SDL 侧没有对应名字。
// 之所以要折进 null 那张码表而不是自己发一套：_glfwInitNull 会拿它填 _glfw.null.keycodes /
// _glfw.null.scancodes，而 glfwGetKeyScancode / glfwGetScancodeName 我们直接沿用了 null 的实现，
// 注入事件时给的 scancode 必须落在这同一张表里，否则那两个入口点回的是 -1。

// 别名：RETURN->ENTER EQUALS->EQUAL KP_MINUS->KP_SUBTRACT KP_PLUS->KP_ADD KP_PERIOD->KP_DECIMAL
//       KP_EQUALS->KP_EQUAL APPLICATION->MENU NUMLOCKCLEAR->NUM_LOCK CAPSLOCK->CAPS_LOCK
//       SCROLLLOCK->SCROLL_LOCK PRINTSCREEN->PRINT_SCREEN GRAVE->GRAVE_ACCENT
//       LEFTBRACKET->LEFT_BRACKET RIGHTBRACKET->RIGHT_BRACKET PAGEUP->PAGE_UP PAGEDOWN->PAGE_DOWN
//       LCTRL->LEFT_CONTROL RCTRL->RIGHT_CONTROL LSHIFT->LEFT_SHIFT RSHIFT->RIGHT_SHIFT
//       LALT->LEFT_ALT RALT->RIGHT_ALT LGUI->LEFT_SUPER RGUI->RIGHT_SUPER
//       INTERNATIONAL1->WORLD_1 INTERNATIONAL2->WORLD_2 KP_COMMA->KP_DECIMAL


    case SDL_SCANCODE_A: return GLFW_NULL_SC_A;  // null 码 44
    case SDL_SCANCODE_B: return GLFW_NULL_SC_B;  // null 码 45
    case SDL_SCANCODE_C: return GLFW_NULL_SC_C;  // null 码 46
    case SDL_SCANCODE_D: return GLFW_NULL_SC_D;  // null 码 47
    case SDL_SCANCODE_E: return GLFW_NULL_SC_E;  // null 码 48
    case SDL_SCANCODE_F: return GLFW_NULL_SC_F;  // null 码 49
    case SDL_SCANCODE_G: return GLFW_NULL_SC_G;  // null 码 50
    case SDL_SCANCODE_H: return GLFW_NULL_SC_H;  // null 码 51
    case SDL_SCANCODE_I: return GLFW_NULL_SC_I;  // null 码 52
    case SDL_SCANCODE_J: return GLFW_NULL_SC_J;  // null 码 53
    case SDL_SCANCODE_K: return GLFW_NULL_SC_K;  // null 码 54
    case SDL_SCANCODE_L: return GLFW_NULL_SC_L;  // null 码 55
    case SDL_SCANCODE_M: return GLFW_NULL_SC_M;  // null 码 56
    case SDL_SCANCODE_N: return GLFW_NULL_SC_N;  // null 码 57
    case SDL_SCANCODE_O: return GLFW_NULL_SC_O;  // null 码 58
    case SDL_SCANCODE_P: return GLFW_NULL_SC_P;  // null 码 59
    case SDL_SCANCODE_Q: return GLFW_NULL_SC_Q;  // null 码 60
    case SDL_SCANCODE_R: return GLFW_NULL_SC_R;  // null 码 61
    case SDL_SCANCODE_S: return GLFW_NULL_SC_S;  // null 码 62
    case SDL_SCANCODE_T: return GLFW_NULL_SC_T;  // null 码 63
    case SDL_SCANCODE_U: return GLFW_NULL_SC_U;  // null 码 64
    case SDL_SCANCODE_V: return GLFW_NULL_SC_V;  // null 码 65
    case SDL_SCANCODE_W: return GLFW_NULL_SC_W;  // null 码 66
    case SDL_SCANCODE_X: return GLFW_NULL_SC_X;  // null 码 67
    case SDL_SCANCODE_Y: return GLFW_NULL_SC_Y;  // null 码 68
    case SDL_SCANCODE_Z: return GLFW_NULL_SC_Z;  // null 码 69
    case SDL_SCANCODE_1: return GLFW_NULL_SC_1;  // null 码 8
    case SDL_SCANCODE_2: return GLFW_NULL_SC_2;  // null 码 9
    case SDL_SCANCODE_3: return GLFW_NULL_SC_3;  // null 码 10
    case SDL_SCANCODE_4: return GLFW_NULL_SC_4;  // null 码 11
    case SDL_SCANCODE_5: return GLFW_NULL_SC_5;  // null 码 12
    case SDL_SCANCODE_6: return GLFW_NULL_SC_6;  // null 码 13
    case SDL_SCANCODE_7: return GLFW_NULL_SC_7;  // null 码 14
    case SDL_SCANCODE_8: return GLFW_NULL_SC_8;  // null 码 15
    case SDL_SCANCODE_9: return GLFW_NULL_SC_9;  // null 码 16
    case SDL_SCANCODE_0: return GLFW_NULL_SC_0;  // null 码 7
    case SDL_SCANCODE_RETURN: return GLFW_NULL_SC_ENTER;  // null 码 26
    case SDL_SCANCODE_ESCAPE: return GLFW_NULL_SC_ESCAPE;  // null 码 25
    case SDL_SCANCODE_BACKSPACE: return GLFW_NULL_SC_BACKSPACE;  // null 码 28
    case SDL_SCANCODE_TAB: return GLFW_NULL_SC_TAB;  // null 码 27
    case SDL_SCANCODE_SPACE: return GLFW_NULL_SC_SPACE;  // null 码 1
    case SDL_SCANCODE_MINUS: return GLFW_NULL_SC_MINUS;  // null 码 4
    case SDL_SCANCODE_EQUALS: return GLFW_NULL_SC_EQUAL;  // null 码 18
    case SDL_SCANCODE_LEFTBRACKET: return GLFW_NULL_SC_LEFT_BRACKET;  // null 码 19
    case SDL_SCANCODE_RIGHTBRACKET: return GLFW_NULL_SC_RIGHT_BRACKET;  // null 码 21
    case SDL_SCANCODE_BACKSLASH: return GLFW_NULL_SC_BACKSLASH;  // null 码 20
    case SDL_SCANCODE_SEMICOLON: return GLFW_NULL_SC_SEMICOLON;  // null 码 17
    case SDL_SCANCODE_APOSTROPHE: return GLFW_NULL_SC_APOSTROPHE;  // null 码 2
    case SDL_SCANCODE_GRAVE: return GLFW_NULL_SC_GRAVE_ACCENT;  // null 码 22
    case SDL_SCANCODE_COMMA: return GLFW_NULL_SC_COMMA;  // null 码 3
    case SDL_SCANCODE_PERIOD: return GLFW_NULL_SC_PERIOD;  // null 码 5
    case SDL_SCANCODE_SLASH: return GLFW_NULL_SC_SLASH;  // null 码 6
    case SDL_SCANCODE_CAPSLOCK: return GLFW_NULL_SC_CAPS_LOCK;  // null 码 39
    case SDL_SCANCODE_F1: return GLFW_NULL_SC_F1;  // null 码 70
    case SDL_SCANCODE_F2: return GLFW_NULL_SC_F2;  // null 码 71
    case SDL_SCANCODE_F3: return GLFW_NULL_SC_F3;  // null 码 72
    case SDL_SCANCODE_F4: return GLFW_NULL_SC_F4;  // null 码 73
    case SDL_SCANCODE_F5: return GLFW_NULL_SC_F5;  // null 码 74
    case SDL_SCANCODE_F6: return GLFW_NULL_SC_F6;  // null 码 75
    case SDL_SCANCODE_F7: return GLFW_NULL_SC_F7;  // null 码 76
    case SDL_SCANCODE_F8: return GLFW_NULL_SC_F8;  // null 码 77
    case SDL_SCANCODE_F9: return GLFW_NULL_SC_F9;  // null 码 78
    case SDL_SCANCODE_F10: return GLFW_NULL_SC_F10;  // null 码 79
    case SDL_SCANCODE_F11: return GLFW_NULL_SC_F11;  // null 码 80
    case SDL_SCANCODE_F12: return GLFW_NULL_SC_F12;  // null 码 81
    case SDL_SCANCODE_PRINTSCREEN: return GLFW_NULL_SC_PRINT_SCREEN;  // null 码 42
    case SDL_SCANCODE_SCROLLLOCK: return GLFW_NULL_SC_SCROLL_LOCK;  // null 码 40
    case SDL_SCANCODE_PAUSE: return GLFW_NULL_SC_PAUSE;  // null 码 43
    case SDL_SCANCODE_INSERT: return GLFW_NULL_SC_INSERT;  // null 码 29
    case SDL_SCANCODE_HOME: return GLFW_NULL_SC_HOME;  // null 码 37
    case SDL_SCANCODE_PAGEUP: return GLFW_NULL_SC_PAGE_UP;  // null 码 35
    case SDL_SCANCODE_DELETE: return GLFW_NULL_SC_DELETE;  // null 码 30
    case SDL_SCANCODE_END: return GLFW_NULL_SC_END;  // null 码 38
    case SDL_SCANCODE_PAGEDOWN: return GLFW_NULL_SC_PAGE_DOWN;  // null 码 36
    case SDL_SCANCODE_RIGHT: return GLFW_NULL_SC_RIGHT;  // null 码 31
    case SDL_SCANCODE_LEFT: return GLFW_NULL_SC_LEFT;  // null 码 32
    case SDL_SCANCODE_DOWN: return GLFW_NULL_SC_DOWN;  // null 码 33
    case SDL_SCANCODE_UP: return GLFW_NULL_SC_UP;  // null 码 34
    case SDL_SCANCODE_NUMLOCKCLEAR: return GLFW_NULL_SC_NUM_LOCK;  // null 码 41
    case SDL_SCANCODE_KP_DIVIDE: return GLFW_NULL_SC_KP_DIVIDE;  // null 码 106
    case SDL_SCANCODE_KP_MULTIPLY: return GLFW_NULL_SC_KP_MULTIPLY;  // null 码 107
    case SDL_SCANCODE_KP_MINUS: return GLFW_NULL_SC_KP_SUBTRACT;  // null 码 108
    case SDL_SCANCODE_KP_PLUS: return GLFW_NULL_SC_KP_ADD;  // null 码 109
    case SDL_SCANCODE_KP_ENTER: return GLFW_NULL_SC_KP_ENTER;  // null 码 110
    case SDL_SCANCODE_KP_1: return GLFW_NULL_SC_KP_1;  // null 码 96
    case SDL_SCANCODE_KP_2: return GLFW_NULL_SC_KP_2;  // null 码 97
    case SDL_SCANCODE_KP_3: return GLFW_NULL_SC_KP_3;  // null 码 98
    case SDL_SCANCODE_KP_4: return GLFW_NULL_SC_KP_4;  // null 码 99
    case SDL_SCANCODE_KP_5: return GLFW_NULL_SC_KP_5;  // null 码 100
    case SDL_SCANCODE_KP_6: return GLFW_NULL_SC_KP_6;  // null 码 101
    case SDL_SCANCODE_KP_7: return GLFW_NULL_SC_KP_7;  // null 码 102
    case SDL_SCANCODE_KP_8: return GLFW_NULL_SC_KP_8;  // null 码 103
    case SDL_SCANCODE_KP_9: return GLFW_NULL_SC_KP_9;  // null 码 104
    case SDL_SCANCODE_KP_0: return GLFW_NULL_SC_KP_0;  // null 码 95
    case SDL_SCANCODE_KP_PERIOD: return GLFW_NULL_SC_KP_DECIMAL;  // null 码 105
    case SDL_SCANCODE_APPLICATION: return GLFW_NULL_SC_MENU;  // null 码 120
    case SDL_SCANCODE_KP_EQUALS: return GLFW_NULL_SC_KP_EQUAL;  // null 码 111
    case SDL_SCANCODE_F13: return GLFW_NULL_SC_F13;  // null 码 82
    case SDL_SCANCODE_F14: return GLFW_NULL_SC_F14;  // null 码 83
    case SDL_SCANCODE_F15: return GLFW_NULL_SC_F15;  // null 码 84
    case SDL_SCANCODE_F16: return GLFW_NULL_SC_F16;  // null 码 85
    case SDL_SCANCODE_F17: return GLFW_NULL_SC_F17;  // null 码 86
    case SDL_SCANCODE_F18: return GLFW_NULL_SC_F18;  // null 码 87
    case SDL_SCANCODE_F19: return GLFW_NULL_SC_F19;  // null 码 88
    case SDL_SCANCODE_F20: return GLFW_NULL_SC_F20;  // null 码 89
    case SDL_SCANCODE_F21: return GLFW_NULL_SC_F21;  // null 码 90
    case SDL_SCANCODE_F22: return GLFW_NULL_SC_F22;  // null 码 91
    case SDL_SCANCODE_F23: return GLFW_NULL_SC_F23;  // null 码 92
    case SDL_SCANCODE_F24: return GLFW_NULL_SC_F24;  // null 码 93
    case SDL_SCANCODE_INTERNATIONAL1: return GLFW_NULL_SC_WORLD_1;  // null 码 23
    case SDL_SCANCODE_INTERNATIONAL2: return GLFW_NULL_SC_WORLD_2;  // null 码 24
    case SDL_SCANCODE_LCTRL: return GLFW_NULL_SC_LEFT_CONTROL;  // null 码 113
    case SDL_SCANCODE_LSHIFT: return GLFW_NULL_SC_LEFT_SHIFT;  // null 码 112
    case SDL_SCANCODE_LALT: return GLFW_NULL_SC_LEFT_ALT;  // null 码 114
    case SDL_SCANCODE_LGUI: return GLFW_NULL_SC_LEFT_SUPER;  // null 码 115
    case SDL_SCANCODE_RCTRL: return GLFW_NULL_SC_RIGHT_CONTROL;  // null 码 117
    case SDL_SCANCODE_RSHIFT: return GLFW_NULL_SC_RIGHT_SHIFT;  // null 码 116
    case SDL_SCANCODE_RALT: return GLFW_NULL_SC_RIGHT_ALT;  // null 码 118
    case SDL_SCANCODE_RGUI: return GLFW_NULL_SC_RIGHT_SUPER;  // null 码 119
