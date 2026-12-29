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
