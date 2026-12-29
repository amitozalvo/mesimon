// Use the SDK layout of socket_fdinfo (a union not exposed by libc).
#include <errno.h>
#include <libproc.h>
#include <string.h>
#include <sys/socket.h>

// 1 for this exact listener, 0 for a different or closed descriptor,
// negative errno for an incomplete inspection.
int mesimon_listener(pid_t pid, int fd, const char *path) {
    struct socket_fdinfo info;
    int n = proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, &info, sizeof info);
    if (n != sizeof info) {
        if (!n && (errno == ESRCH || errno == EBADF || errno == ENOENT))
            return 0;
        return -(n || !errno ? EIO : errno);
    }
    const struct socket_info *s = &info.psi;
    if (s->soi_kind != SOCKINFO_UN || s->soi_type != SOCK_STREAM ||
        !(s->soi_options & SO_ACCEPTCONN))
        return 0;
    const struct sockaddr_un *addr = &s->soi_proto.pri_un.unsi_addr.ua_sun;
    return addr->sun_family == AF_UNIX &&
        strncmp(addr->sun_path, path, sizeof addr->sun_path) == 0;
}

// Use task names, never task control ports. A PID alone cannot identify a
// process across exec/exit and reuse. Resolve the signal entry point lazily
// so a system without it can still launch Mesimon.
#include <dlfcn.h>
#include <mach/mach.h>
#include <signal.h>

int mesimon_token(pid_t pid, audit_token_t *token) {
    mach_port_t name = MACH_PORT_NULL;
    if (task_name_for_pid(mach_task_self(), pid, &name) != KERN_SUCCESS)
        return EPERM;
    mach_msg_type_number_t n = TASK_AUDIT_TOKEN_COUNT;
    kern_return_t kr = task_info(name, TASK_AUDIT_TOKEN, (task_info_t)token, &n);
    mach_port_deallocate(mach_task_self(), name);
    return kr == KERN_SUCCESS && n == TASK_AUDIT_TOKEN_COUNT ? 0 : EPERM;
}

int mesimon_rebind(audit_token_t *token, int send_signal) {
    int (*send)(audit_token_t *, int) =
        dlsym(RTLD_DEFAULT, "proc_signal_with_audittoken");
    if (!send) return ENOTSUP;
    return send_signal ? send(token, SIGUSR1) : 0;
}
