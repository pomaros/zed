/* SPDX-License-Identifier: MIT */
/* Copyright (c) 2026 John Knipper */

/*
 * single_instance.c - one Zed per release channel, the AROS way: a public
 * message port named after the channel.
 *
 * The first Zed adds the port; a later one finds it, sends its open request
 * (NUL-separated URLs) and exits, as `zed` does through a socket on Linux.
 *
 * A Zed that crashed leaves its port in the system list, so a sender first
 * checks, under the task list lock, that the owning process and the task the
 * port signals still exist; a stale port is removed and the new Zed takes
 * the name. The port is allocated public memory, never part of the program
 * image, so a stale one stays readable after its owner's code is unloaded.
 *
 * The port is added before the GUI starts, with PA_IGNORE: a request that
 * arrives early waits in the queue until the listener thread adopts the port
 * (its own signal bit) with zed_aros_instance_listen().
 */

#include <proto/exec.h>
#include <proto/dos.h>
#include <proto/task.h>
#include <exec/ports.h>
#include <exec/memory.h>
#include <resources/task.h>
#include <stdlib.h>
#include <string.h>

#define INSTANCE_MAGIC  0x5a454431ul   /* "ZED1" */
#define INSTANCE_NAME   64
#define INSTANCE_DATA   (64ul << 10)
#define REPLY_TICKS     5              /* 1/10 s between reply checks */
#define REPLY_TRIES     100            /* 10 s */

struct InstancePort
{
    struct MsgPort  mp;
    ULONG           magic;
    struct Task    *owner;
    char            name[INSTANCE_NAME];
};

struct InstanceMessage
{
    struct Message  msg;
    ULONG           length;
    char            data[];
};

/* The task.resource stubs call through this global. */
APTR TaskResBase;

static BOOL open_task_resource(void)
{
    if (TaskResBase == NULL)
        TaskResBase = OpenResource("task.resource");
    return TaskResBase != NULL;
}

static struct InstancePort *instance;
/* Set under Forbid() when the port leaves the system; the listener reads it
 * under Forbid() before it touches the port. */
static volatile int instance_closed;
static struct Task *instance_listener;
static BYTE instance_signal = -1;

/* Under LockTaskList() and Forbid(): is the instance behind this port alive?
 * Its owning process must exist, and so must the task the port signals once
 * a listener has adopted it. One walk of the list checks both. */
static BOOL instance_alive(struct TaskList *tasks, struct MsgPort *port)
{
    struct InstancePort *ip = (struct InstancePort *)port;
    struct Task *listener, *each;
    BOOL owner = FALSE, signalled;

    if (ip->magic != INSTANCE_MAGIC)
        return TRUE;    /* someone else's port: leave it alone */
    listener = (ip->mp.mp_Flags & PF_ACTION) == PA_SIGNAL ? ip->mp.mp_SigTask : NULL;
    signalled = listener == NULL;
    while ((each = NextTaskEntry(tasks, LTF_ALL)) != NULL)
    {
        if (each == ip->owner)
            owner = TRUE;
        if (each == listener)
            signalled = TRUE;
    }
    return owner && signalled;
}

static void instance_close(void)
{
    struct Message *msg;

    Forbid();
    if (instance != NULL && !instance_closed)
    {
        RemPort(&instance->mp);
        while ((msg = GetMsg(&instance->mp)) != NULL)
            ReplyMsg(msg);
        instance_closed = 1;
        FreeVec(instance);
        instance = NULL;
    }
    Permit();
    if (instance_listener != NULL && instance_signal >= 0)
        Signal(instance_listener, 1ul << instance_signal);
}

/* 1: this process owns the name now; 0: another live Zed owns it;
 * -1: no memory or no task.resource. */
int zed_aros_instance_claim(const char *name)
{
    struct TaskList *tasks;
    struct MsgPort *port;
    struct InstancePort *ip;
    int claimed = 0;

    if (!open_task_resource() || strlen(name) >= INSTANCE_NAME)
        return -1;
    ip = AllocVec(sizeof(*ip), MEMF_PUBLIC | MEMF_CLEAR);
    if (ip == NULL)
        return -1;
    tasks = LockTaskList(LTF_ALL);
    if (tasks == NULL)
    {
        FreeVec(ip);
        return -1;
    }
    Forbid();
    port = FindPort((STRPTR)name);
    if (port != NULL && !instance_alive(tasks, port))
    {
        /* A crashed Zed's port: its owner is gone, nobody else holds it. */
        RemPort(port);
        FreeVec(port);
        port = NULL;
    }
    if (port == NULL)
    {
        strcpy(ip->name, name);
        ip->magic = INSTANCE_MAGIC;
        ip->owner = FindTask(NULL);
        ip->mp.mp_Node.ln_Type = NT_MSGPORT;
        ip->mp.mp_Node.ln_Name = ip->name;
        ip->mp.mp_Flags = PA_IGNORE;
        NEWLIST(&ip->mp.mp_MsgList);
        AddPort(&ip->mp);
        instance = ip;
        instance_closed = 0;
        claimed = 1;
    }
    Permit();
    UnLockTaskList(tasks, LTF_ALL);
    if (!claimed)
        FreeVec(ip);
    else
        atexit(instance_close);
    return claimed;
}

/* 0: delivered; 1: no live instance (a stale port was removed: claim again);
 * 2: the instance did not answer within 10 s; -1: no memory or too long. */
int zed_aros_instance_forward(const char *name, const char *data, unsigned long length)
{
    struct TaskList *tasks;
    struct MsgPort *reply, *port;
    struct InstanceMessage *msg;
    int result;
    int tries;

    if (!open_task_resource() || length > INSTANCE_DATA)
        return -1;
    reply = CreateMsgPort();
    if (reply == NULL)
        return -1;
    msg = AllocVec(sizeof(*msg) + length, MEMF_PUBLIC | MEMF_CLEAR);
    if (msg == NULL)
    {
        DeleteMsgPort(reply);
        return -1;
    }
    msg->msg.mn_Node.ln_Type = NT_MESSAGE;
    msg->msg.mn_ReplyPort = reply;
    msg->msg.mn_Length = sizeof(*msg);
    msg->length = length;
    memcpy(msg->data, data, length);

    tasks = LockTaskList(LTF_ALL);
    if (tasks == NULL)
    {
        FreeVec(msg);
        DeleteMsgPort(reply);
        return -1;
    }
    Forbid();
    port = FindPort((STRPTR)name);
    if (port == NULL)
        result = 1;
    else if (!instance_alive(tasks, port))
    {
        RemPort(port);
        FreeVec(port);
        result = 1;
    }
    else
    {
        PutMsg(port, &msg->msg);
        result = 0;
    }
    Permit();
    UnLockTaskList(tasks, LTF_ALL);

    if (result != 0)
    {
        FreeVec(msg);
        DeleteMsgPort(reply);
        return result;
    }
    for (tries = 0; tries < REPLY_TRIES; tries++)
    {
        if (GetMsg(reply) != NULL)
        {
            FreeVec(msg);
            DeleteMsgPort(reply);
            return 0;
        }
        Delay(REPLY_TICKS);
    }
    /* The instance holds the message and may still reply into the port:
     * both stay allocated. */
    return 2;
}

/* On the listener thread: take the port's signal. 0, or -1 when closed. */
int zed_aros_instance_listen(void)
{
    BYTE signal = AllocSignal(-1);
    int result = -1;

    if (signal < 0)
        return -1;
    Forbid();
    if (instance != NULL && !instance_closed)
    {
        instance_listener = FindTask(NULL);
        instance_signal = signal;
        instance->mp.mp_SigBit = signal;
        instance->mp.mp_SigTask = instance_listener;
        instance->mp.mp_Flags = PA_SIGNAL;
        if (!IsListEmpty(&instance->mp.mp_MsgList))
            Signal(instance_listener, 1ul << signal);
        result = 0;
    }
    Permit();
    if (result != 0)
        FreeSignal(signal);
    return result;
}

/* On the listener thread: the next request, copied into buffer (at most
 * capacity bytes). Its length, or -1 once the port is closed. */
long zed_aros_instance_next(char *buffer, unsigned long capacity)
{
    for (;;)
    {
        struct InstanceMessage *msg;
        long length;

        Forbid();
        if (instance_closed || instance == NULL)
        {
            Permit();
            return -1;
        }
        msg = (struct InstanceMessage *)GetMsg(&instance->mp);
        if (msg != NULL)
        {
            length = msg->length < capacity ? msg->length : capacity;
            memcpy(buffer, msg->data, length);
            ReplyMsg(&msg->msg);
            Permit();
            return length;
        }
        Permit();
        Wait(1ul << instance_signal);
    }
}
