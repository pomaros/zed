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
 *
 * PATH: see zed_aros_command_path().
 */

#include <proto/dos.h>
#include <proto/exec.h>
#include <dos/dosextens.h>
#include <exec/tasks.h>
#include <string.h>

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

/*
 * The Shell's command path (C:Path) in order, then C:, separated by ';':
 * where posix_spawnp() looks for a name after PATH. aros_set_path() in
 * main.rs appends it to PATH, so code that searches PATH itself (language
 * server lookup) finds the same programs. Called on the main Process, which
 * has the Shell. Returns the length written, or -1 when it does not fit.
 */
long zed_aros_command_path(char *buffer, unsigned long size)
{
    struct CommandLineInterface *cli = Cli();
    unsigned long used = 0;
    BPTR *node;
    char name[512];

    if (size < 3)
        return -1;
    buffer[0] = '\0';
    for (node = cli ? BADDR(cli->cli_CommandDir) : NULL; node; node = BADDR(node[0]))
    {
        unsigned long length;

        if (!node[1] || !NameFromLock(node[1], (STRPTR)name, sizeof(name)))
            continue;
        length = strlen(name);
        if (used + length + 1 >= size)
            return -1;
        memcpy(buffer + used, name, length);
        used += length;
        buffer[used++] = ';';
    }
    if (used + 3 > size)
        return -1;
    memcpy(buffer + used, "C:", 3);
    return (long)(used + 2);
}
