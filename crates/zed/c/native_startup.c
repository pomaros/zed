/* SPDX-License-Identifier: MIT */
/* Copyright (c) 2026 John Knipper */

/*
 * native_startup.c - what the Zed process needs from DOS before the GUI
 * boots, called first thing from the Rust `main`.
 *
 * Stack: GPUI's dispatch and layout recursion needs megabytes of stack; a
 * shell hands a command tens of kilobytes, and in AROS's single address
 * space an overflow corrupts neighbouring tasks (emul-handler and
 * graphics.library faults that point nowhere near Zed). `__stack` asks the
 * C start-up (compiler/startup/startup.c) for 16 MB: it allocates that stack
 * and switches to it before any initialiser runs, from a shell and from
 * Workbench alike. zed_aros_check_stack() only verifies the result.
 *
 * Requesters: a file manager probes paths and volumes as routine business
 * (and embedded code, sqlite's VFS path walk, probes names like "/System:");
 * with pr_WindowPtr = -1 DOS returns ERROR_DEVICE_NOT_MOUNTED instead of
 * blocking the task on a "Please insert volume" requester. The convention of
 * every Amiga file manager.
 */

#include <proto/dos.h>
#include <proto/exec.h>
#include <dos/dosextens.h>
#include <exec/tasks.h>

#define ZED_STACK_MIN (8ul << 20)

/* Read by the C start-up. */
ULONG __stack = 16ul << 20;

/* Returns 0 when the stack is large enough, otherwise the return code the
 * process must exit with. */
int zed_aros_check_stack(void)
{
    struct Task *me = FindTask(NULL);

    if ((unsigned long)((char *)me->tc_SPUpper - (char *)me->tc_SPLower) >= ZED_STACK_MIN)
        return 0;
    PutStr("Zed: the system did not provide the 16 MB stack it asked for; "
           "run it after `Stack 16777216`\n");
    return 20;
}

void zed_aros_prepare_process(void)
{
    struct Process *me = (struct Process *)FindTask(NULL);
    me->pr_WindowPtr = (APTR)-1;
}
