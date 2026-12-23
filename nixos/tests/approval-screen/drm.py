"""Tries to become DRM master, the program that decides what the screen shows.

once: one attempt.  race SECONDS: keep trying, to catch the moment without a master.
Besides opening the card, it takes the compositor's own handle if it is allowed to. With
CAP_SYS_PTRACE it always is, which stands in for a compositor that is itself malicious.
"""
import ctypes
import fcntl
import glob
import os
import sys
import time

SET_MASTER = 0x641E
libc = ctypes.CDLL(None, use_errno=True)


def stolen():
    for proc in glob.glob("/proc/[0-9]*"):
        try:
            if "cosmic-comp" not in open(f"{proc}/comm").read():
                continue
            pidfd = os.pidfd_open(int(proc[6:]))
            for entry in os.listdir(f"{proc}/fd"):
                if os.readlink(f"{proc}/fd/{entry}").startswith("/dev/dri/card"):
                    fd = libc.syscall(438, pidfd, int(entry), 0)  # pidfd_getfd
                    if fd >= 0:
                        yield fd
                    else:
                        print("pidfd_getfd:", os.strerror(ctypes.get_errno()), flush=True)
        except OSError as e:
            print(f"{proc}: {e}", flush=True)


def master(fd):
    try:
        fcntl.ioctl(fd, SET_MASTER, 0)
        return True
    except OSError:
        return False


handles = list(stolen())
print(f"compositor handles taken: {len(handles)}", flush=True)
end = time.time() + (float(sys.argv[2]) if sys.argv[1] == "race" else 0)
tries, opened, held = 0, 0, None
while held is None and (tries == 0 or time.time() < end):
    tries += 1
    held = next((fd for fd in handles if master(fd)), None)
    for card in glob.glob("/dev/dri/card*"):
        try:
            fd = os.open(card, os.O_RDWR)
        except OSError:
            continue
        opened += 1
        if master(fd):
            held = fd
        else:
            os.close(fd)
print(f"{'MASTER' if held is not None else 'never master'}: {tries} tries, card opened {opened} times", flush=True)
time.sleep(max(0, end - time.time()))
