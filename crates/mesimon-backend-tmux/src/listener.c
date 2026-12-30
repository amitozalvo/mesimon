// Inspect active AF_UNIX SOCK_STREAM listeners on macOS via
// sysctlbyname("net.local.stream.pcblist_n"), which walks unp_shead in kernel
// memory without touching any process's fileproc table (avoiding XNU's
// fp_get_ftype + closef_locked -> SS_DRAINING EBADF race, T-2185).
#include <dlfcn.h>
#include <errno.h>
#include <libproc.h>
#include <mach/mach.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/proc.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <sys/socketvar.h>
#include <sys/sysctl.h>
#include <sys/un.h>
#include <sys/unpcb.h>

// Private externalized PCB TLV tags and structs from XNU
// bsd/sys/socketvar.h and bsd/sys/unpcb.h (used by macOS netstat -f unix).
#define MESIMON_XSO_SOCKET      0x001U
#define MESIMON_XSO_UNPCB       0x200U
#define MESIMON_SOF_DELEGATED   0x4000U

#define MESIMON_ROUNDUP64(a) \
    ((a) > 0 ? (1 + (((size_t)(a) - 1) | (sizeof(uint64_t) - 1))) : sizeof(uint64_t))

#pragma pack(4)
struct mesimon_xgen_n {
    uint32_t xgn_len;
    uint32_t xgn_kind;
};

// XNU bsd/sys/socketvar.h: struct xsocket_n (104 bytes).
struct mesimon_xsocket_n {
    uint32_t    xso_len;
    uint32_t    xso_kind;
    uint64_t    xso_so;
    short       so_type;
    uint32_t    so_options;
    short       so_linger;
    short       so_state;
    uint64_t    so_pcb;
    int         xso_protocol;
    int         xso_family;
    short       so_qlen;
    short       so_incqlen;
    short       so_qlimit;
    short       so_timeo;
    uint16_t    so_error;
    pid_t       so_pgid;
    uint32_t    so_oobmark;
    uid_t       so_uid;
    pid_t       so_last_pid;
    pid_t       so_e_pid;
    uint64_t    so_gencnt;
    uint32_t    so_flags;
    uint32_t    so_flags1;
    int32_t     so_usecount;
    int32_t     so_retaincnt;
    uint32_t    xso_filter_flags;
};

union mesimon_xunp_sockaddr {
    struct sockaddr_un ua_sun;
    char               ua_dummy[256];
};

// XNU bsd/sys/unpcb.h: struct xunpcb_n (588 bytes).
struct mesimon_xunpcb_n {
    uint32_t                    xunp_len;
    uint32_t                    xunp_kind;
    uint64_t                    xunp_unp;
    uint64_t                    unp_vnode;
    uint64_t                    unp_conn;
    uint64_t                    unp_refs;
    uint64_t                    unp_nextref;
    uint64_t                    unp_gencnt;
    int                         unp_flags;
    int                         unp_cc;
    int                         unp_mbcnt;
    uint64_t                    unp_reserved;
    union mesimon_xunp_sockaddr xu_addr;
    union mesimon_xunp_sockaddr xu_caddr;
};
#pragma pack()

_Static_assert(sizeof(struct xunpgen) == 24, "xunpgen size");
_Static_assert(sizeof(struct mesimon_xsocket_n) == 104, "xsocket_n size");
_Static_assert(offsetof(struct mesimon_xsocket_n, so_type) == 16, "so_type offset");
_Static_assert(offsetof(struct mesimon_xsocket_n, so_options) == 20, "so_options offset");
_Static_assert(offsetof(struct mesimon_xsocket_n, so_last_pid) == 68, "so_last_pid offset");
_Static_assert(offsetof(struct mesimon_xsocket_n, so_e_pid) == 72, "so_e_pid offset");
_Static_assert(sizeof(struct mesimon_xunpcb_n) == 588, "xunpcb_n size");
_Static_assert(offsetof(struct mesimon_xunpcb_n, xu_addr) == 76, "xu_addr offset");
_Static_assert(offsetof(struct mesimon_xunpcb_n, xu_addr.ua_sun.sun_path) == 78, "sun_path offset");
_Static_assert(offsetof(struct mesimon_xunpcb_n, xu_caddr) == 332, "xu_caddr offset");

static int mesimon_pid_is_live(pid_t pid) {
    if (pid <= 0) return 0;
    if (kill(pid, 0) != 0 && errno == ESRCH) return 0;
    struct proc_bsdshortinfo sbi;
    memset(&sbi, 0, sizeof sbi);
    errno = 0;
    int r = proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, &sbi, sizeof sbi);
    if (r <= 0) {
        return errno != 0 && errno != ESRCH;
    }
    return sbi.pbsi_status != SZOMB;
}

static void mesimon_push_unique(pid_t *out, size_t cap, size_t *count, pid_t pid) {
    for (size_t i = 0; i < *count && i < cap; i++) {
        if (out[i] == pid) return;
    }
    if (*count < cap) {
        out[*count] = pid;
    }
    (*count)++;
}

// Parse a raw `net.local.stream.pcblist_n` buffer, setting `*gen_mismatch = 1`
// when leading and trailing `xunpgen` generations differ. Exposed for direct
// malformed-framing fail-closed unit tests.
int mesimon_parse_pcblist(
    const uint8_t *buf,
    size_t len,
    const char *path,
    pid_t *out_pids,
    size_t out_cap,
    int *gen_mismatch
) {
    if (!buf || !path || !gen_mismatch || (out_cap > 0 && !out_pids)) {
        return -EINVAL;
    }
    *gen_mismatch = 0;

    if (len < 2 * sizeof(struct xunpgen)) {
        return -EIO;
    }
    struct xunpgen head;
    memcpy(&head, buf, sizeof head);
    if (head.xug_len < sizeof(struct xunpgen)) {
        return -EIO;
    }
    size_t head_step = MESIMON_ROUNDUP64(head.xug_len);
    if (head_step >= len) {
        return -EIO;
    }

    size_t off = head_step;
    int saw_tail = 0;
    int have_unp = 0;
    struct mesimon_xunpcb_n cur_unp;
    size_t count = 0;

    while (off < len) {
        if (len - off < sizeof(struct mesimon_xgen_n)) {
            return -EIO;
        }
        struct mesimon_xgen_n xg;
        memcpy(&xg, buf + off, sizeof xg);
        if (xg.xgn_len < sizeof(struct mesimon_xgen_n)) {
            return -EIO;
        }
        size_t step = MESIMON_ROUNDUP64(xg.xgn_len);
        if (step == 0 || step > len - off) {
            return -EIO;
        }

        if (off + step == len && xg.xgn_len == head.xug_len) {
            if (have_unp || len - off < sizeof(struct xunpgen)) {
                return -EIO;
            }
            struct xunpgen tail;
            memcpy(&tail, buf + off, sizeof tail);
            if (tail.xug_len != head.xug_len) {
                return -EIO;
            }
            if (tail.xug_gen != head.xug_gen) {
                *gen_mismatch = 1;
                return 0;
            }
            saw_tail = 1;
            off += step;
            break;
        }

        if (have_unp && xg.xgn_kind != MESIMON_XSO_SOCKET) {
            return -EIO;
        }

        if (xg.xgn_kind == MESIMON_XSO_UNPCB) {
            if (xg.xgn_len < sizeof(struct mesimon_xunpcb_n)) {
                return -EIO;
            }
            memcpy(&cur_unp, buf + off, sizeof cur_unp);
            have_unp = 1;
        } else if (xg.xgn_kind == MESIMON_XSO_SOCKET) {
            if (!have_unp || xg.xgn_len < sizeof(struct mesimon_xsocket_n)) {
                return -EIO;
            }
            struct mesimon_xsocket_n xs;
            memcpy(&xs, buf + off, sizeof xs);
            have_unp = 0;

            const struct sockaddr_un *addr = &cur_unp.xu_addr.ua_sun;
            if (xs.so_type == SOCK_STREAM &&
                (xs.so_options & SO_ACCEPTCONN) != 0 &&
                addr->sun_family == AF_UNIX &&
                strncmp(addr->sun_path, path, sizeof addr->sun_path) == 0) {

                int any_live = 0;
                int delegated =
                    (xs.so_flags & MESIMON_SOF_DELEGATED) != 0 && xs.so_e_pid > 0;
                if (delegated && mesimon_pid_is_live(xs.so_e_pid)) {
                    mesimon_push_unique(out_pids, out_cap, &count, xs.so_e_pid);
                    any_live = 1;
                }
                if (xs.so_last_pid > 0 && mesimon_pid_is_live(xs.so_last_pid)) {
                    mesimon_push_unique(out_pids, out_cap, &count, xs.so_last_pid);
                    any_live = 1;
                }
                if (!any_live && !delegated && xs.so_e_pid > 0 &&
                    mesimon_pid_is_live(xs.so_e_pid)) {
                    mesimon_push_unique(out_pids, out_cap, &count, xs.so_e_pid);
                    any_live = 1;
                }
                if (!any_live) {
                    return -ESRCH;
                }
            }
        }
        off += step;
    }

    if (!saw_tail || have_unp) {
        return -EIO;
    }
    if (count > (size_t)INT32_MAX) {
        return -EOVERFLOW;
    }
    return (int)count;
}

// Inspect all AF_UNIX SOCK_STREAM listeners bound to `path` (including after
// unlink). Writes unique live owner PIDs into `out_pids` (up to `out_cap`) and
// returns the total unique owner count (>= 0), or negative errno on failure,
// malformed PCB framing, or an orphaned live listener whose binder PID died.
int mesimon_listeners(const char *path, pid_t *out_pids, size_t out_cap) {
    if (!path || (out_cap > 0 && !out_pids)) return -EINVAL;
    struct sockaddr_un dummy_sun;
    if (strlen(path) > sizeof(dummy_sun.sun_path)) {
        return 0;
    }

    for (int gen_attempt = 0; gen_attempt < 4; gen_attempt++) {
        size_t needed = 0;
        if (sysctlbyname("net.local.stream.pcblist_n", NULL, &needed, NULL, 0) != 0) {
            return -(errno ? errno : EIO);
        }

        uint8_t *buf = NULL;
        size_t len = 0;
        size_t alloc = needed + 65536;
        int fetched = 0;
        for (int attempt = 0; attempt < 8; attempt++) {
            uint8_t *next = realloc(buf, alloc);
            if (!next) {
                free(buf);
                return -ENOMEM;
            }
            buf = next;
            memset(buf, 0, alloc);
            len = alloc;
            if (sysctlbyname("net.local.stream.pcblist_n", buf, &len, NULL, 0) == 0) {
                fetched = 1;
                break;
            }
            if (errno != ENOMEM) {
                int e = errno ? errno : EIO;
                free(buf);
                return -e;
            }
            if (alloc > (128ULL << 20)) {
                free(buf);
                return -ENOMEM;
            }
            alloc *= 2;
        }
        if (!fetched) {
            free(buf);
            return -ENOMEM;
        }

        int gen_mismatch = 0;
        int rc = mesimon_parse_pcblist(buf, len, path, out_pids, out_cap, &gen_mismatch);
        free(buf);
        if (rc < 0) {
            return rc;
        }
        if (gen_mismatch && gen_attempt < 3) {
            continue;
        }
        if (gen_mismatch) {
            return -EAGAIN;
        }
        return rc;
    }

    return -EIO;
}

// Use task names, never task control ports. A PID alone cannot identify a
// process across exec/exit and reuse. Resolve the signal entry point lazily
// so a system without it can still launch Mesimon.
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
