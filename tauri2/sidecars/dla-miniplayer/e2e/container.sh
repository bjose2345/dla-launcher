#!/bin/sh
# Inside the e2e container only (run.sh starts it). The dummy X server runs as
# the same unprivileged user as the checks, as Xwayland or a rootless Xorg does
# on a desktop: a root X server in a container refuses that user's shared
# memory (MIT-SHM BadAccess), and Mesa's software renderers then draw nothing
# or fall back, which says nothing about a real desktop. The rootx scenario
# shows that case on a second, root X server. nofont hides the Japanese fonts
# first, which needs root too.
set -u
as_user() {
  su ubuntu -s /bin/sh -c "cd /tmp && HOME=/home/ubuntu XDG_RUNTIME_DIR=/tmp/xdg $*"
}
mkdir -p -m 1777 /tmp/.X11-unix
mkdir -p -m 700 /tmp/xdg && chown ubuntu /tmp/xdg
as_user "/usr/lib/xorg/Xorg :99 -config /e2e/xorg-dummy.conf -logfile /tmp/xorg.log \
  -noreset -nolisten tcp >/dev/null 2>&1 &"
for _ in $(seq 50); do
  as_user "DISPLAY=:99 xdpyinfo >/dev/null 2>&1" && break
  sleep 0.2
done

checks() {
  as_user "DISPLAY=:99 dbus-run-session -- python3 -I /e2e/check.py $*"
}

all="main captions reopen deck marquee look cost pictures close openbox nowm opengl nographics protocol rootx nofont"
wanted="${*:-$all}"
listed() { printf '%s\n' $wanted | grep -qx "$1"; }
others="$(printf '%s\n' $wanted | grep -vx -e nofont -e rootx | tr '\n' ' ')"
[ -n "$others" ] && checks $others
if listed rootx; then
  /usr/lib/xorg/Xorg :98 -config /e2e/xorg-dummy.conf -logfile /tmp/xorg-root.log \
    -noreset -nolisten tcp >/dev/null 2>&1 &
  sleep 3
  DISPLAY=:98 xhost +si:localuser:ubuntu >/dev/null
  checks rootx
fi
if listed nofont; then
  mv /usr/share/fonts/opentype/noto /root/noto-hidden
  checks nofont
  mv /root/noto-hidden /usr/share/fonts/opentype/noto
fi
python3 -I /e2e/check.py --summary
