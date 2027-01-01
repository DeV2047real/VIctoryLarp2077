/* [nvfix] A call into the title's code that reports a crash in it instead of ending the game,
 * after VISE 1.2.1 (MIT, letilav0) core/src/fault_guard.cpp (`invoke_seh_raw`, `seh_filter`):
 * Windows' structured exception handling, which Rust has no syntax for. Used by the runner's
 * VISE money natives (`cash.rs`); `larp_hle_guarded` is declared there. */

#include <windows.h>

typedef void (*larp_guarded_fn)(void *);

/* What crashed, for the log (VISE `CapturedFault`). */
typedef struct {
    unsigned int code;
    unsigned int has_access;
    unsigned long long address;
    unsigned long long ip;
    unsigned long long access;
    unsigned long long target;
} larp_fault;

/* A Rust panic (or a C++ exception) is raised as this code: it is not a crash, so it goes on. */
#define MSVC_EXCEPTION 0xE06D7363u

static LONG filter(EXCEPTION_POINTERS *info, larp_fault *out)
{
    DWORD code;
    if (!info || !info->ExceptionRecord)
        return EXCEPTION_CONTINUE_SEARCH;
    code = info->ExceptionRecord->ExceptionCode;
    /* A debugger's, Rust's own, and a stack overflow (which needs the stack VISE reserves for it)
     * go on as they would without the guard. */
    if (code == EXCEPTION_BREAKPOINT || code == EXCEPTION_SINGLE_STEP || code == MSVC_EXCEPTION ||
        code == EXCEPTION_STACK_OVERFLOW)
        return EXCEPTION_CONTINUE_SEARCH;
    if (out) {
        out->code = code;
        out->address = (unsigned long long)info->ExceptionRecord->ExceptionAddress;
        out->ip = out->address;
        if (info->ContextRecord && info->ContextRecord->Rip != 0)
            out->ip = info->ContextRecord->Rip;
        if ((code == EXCEPTION_ACCESS_VIOLATION || code == EXCEPTION_IN_PAGE_ERROR) &&
            info->ExceptionRecord->NumberParameters >= 2) {
            out->has_access = 1;
            out->access = info->ExceptionRecord->ExceptionInformation[0];
            out->target = info->ExceptionRecord->ExceptionInformation[1];
        }
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

/* Runs fn(user); 1 when it crashed (described in *out), 0 when it returned. */
__declspec(noinline) int larp_hle_guarded(larp_guarded_fn fn, void *user, larp_fault *out)
{
    __try {
        fn(user);
        return 0;
    } __except (filter(GetExceptionInformation(), out)) {
        return 1;
    }
}
