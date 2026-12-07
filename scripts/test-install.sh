#!/bin/sh
# Integration test for install.sh. Runs the real installer against a fake release, with fake curl,
# systemctl, loginctl, uname and getconf first on PATH, and a temp HOME and XDG_CONFIG_HOME. Nothing
# on the host is changed. Run: sh scripts/test-install.sh
set -u

root=$(cd "$(dirname "$0")/.." && pwd) || exit 1
installer="$root/install.sh"
version=0.1.0
tarball="sangkar-$version-x86_64-unknown-linux-gnu.tar.gz"
base=$(mktemp -d) || exit 1
trap 'rm -rf "$base"' EXIT
tests=0
fails=0

expect() { # description, command...
  desc=$1
  shift
  tests=$((tests + 1))
  if "$@"; then
    printf 'ok %d - %s\n' "$tests" "$desc"
  else
    fails=$((fails + 1))
    printf 'not ok %d - %s\n' "$tests" "$desc"
  fi
}

logged() { grep -qF -- "$1" "$LOG" 2>/dev/null; }
absent() { ! logged "$1"; }
# No service or linger mutation was recorded.
quiet() { ! grep -qE 'daemon-reload|enable|restart|disable|start|stop' "$LOG" 2>/dev/null; }
unit_has() { grep -qxF -- "$1" "$UNIT" 2>/dev/null; }
# The first line matching $1 comes before the first line matching $2 in the call log.
before() {
  a=$(grep -nF -- "$1" "$LOG" 2>/dev/null | head -n 1 | cut -d: -f1)
  b=$(grep -nF -- "$2" "$LOG" 2>/dev/null | head -n 1 | cut -d: -f1)
  [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]
}

new_case() {
  TMP=$(mktemp -d "$base/case.XXXXXX") || exit 1
  HOME_T=$TMP/home
  XDG=$TMP/xdg
  BIN=$TMP/bin
  UNIT=$XDG/systemd/user/sangkar.service
  LOG=$TMP/calls.log
  OUT=$TMP/out
  FIX=$TMP/fixtures
  FAKE=$TMP/fakebin
  mkdir -p "$HOME_T" "$FAKE" "$FIX" "$TMP/pkg" || exit 1
  unset FAKE_LINGER FAKE_ENABLE_LINGER_RC FAKE_MANAGER_RC FAKE_RESTART_RC

  cat > "$FAKE/curl" <<'EOF'
#!/bin/sh
out= url=
while [ $# -gt 0 ]; do
  case $1 in
    -o) out=$2; shift ;;
    -*) ;;
    *) url=$1 ;;
  esac
  shift
done
src=$FAKE_FIXTURES/${url##*/}
[ -f "$src" ] || exit 22
if [ -n "$out" ]; then cp "$src" "$out"; else cat "$src"; fi
EOF
  cat > "$FAKE/systemctl" <<'EOF'
#!/bin/sh
printf 'systemctl %s\n' "$*" >> "$FAKE_LOG"
case $* in
  *show-environment*) exit "${FAKE_MANAGER_RC:-0}" ;;
  *is-active*) [ -f "$FAKE_STATE" ] || exit 3 ;;
  *restart*) [ "${FAKE_RESTART_RC:-0}" = 0 ] || exit "$FAKE_RESTART_RC"; : > "$FAKE_STATE" ;;
  *"disable --now"*) rm -f "$FAKE_STATE" ;;
esac
exit 0
EOF
  cat > "$FAKE/loginctl" <<'EOF'
#!/bin/sh
printf 'loginctl %s\n' "$*" >> "$FAKE_LOG"
case $* in
  *show-user*) echo "${FAKE_LINGER:-no}" ;;
  *enable-linger*) exit "${FAKE_ENABLE_LINGER_RC:-0}" ;;
esac
exit 0
EOF
  cat > "$FAKE/uname" <<'EOF'
#!/bin/sh
case $1 in -s) echo Linux ;; *) echo x86_64 ;; esac
EOF
  printf '#!/bin/sh\necho "glibc 2.35"\n' > "$FAKE/getconf"
  printf '#!/bin/sh\necho 1000\n' > "$FAKE/id"
  chmod 755 "$FAKE"/*

  # Fake release: a one-binary tarball, its SHA256SUMS, and the release list.
  cat > "$TMP/pkg/sangkar" <<'EOF'
#!/bin/sh
[ "$1 $2" = "daemon status" ] && exit 1
exit 0
EOF
  chmod 755 "$TMP/pkg/sangkar"
  (cd "$TMP/pkg" && tar -czf "$FIX/$tarball" sangkar) || exit 1
  digest=$(sha256sum "$FIX/$tarball" | cut -d' ' -f1)
  printf '%s  %s\n' "$digest" "$tarball" > "$FIX/SHA256SUMS"
  printf '[{"tag_name":"v%s"}]\n' "$version" > "$FIX/releases"
}

# Runs the installer with the fakes; sets $rc, output in $OUT.
run() {
  (
    unset SANGKAR_HOME
    export PATH="$FAKE:$PATH" HOME="$HOME_T" XDG_CONFIG_HOME="$XDG" \
      FAKE_LOG="$LOG" FAKE_FIXTURES="$FIX" FAKE_STATE="$TMP/active" \
      SANGKAR_API_URL=http://fake.invalid/releases \
      SANGKAR_DOWNLOAD_BASE=http://fake.invalid/download/v$version
    sh "$installer" "$@"
  ) > "$OUT" 2>&1
  rc=$?
}

# 1. Default verified install: newest release, unit written, reloaded, enabled, restarted, linger on.
new_case
run --bin-dir "$BIN"
expect "default install exits 0" test "$rc" -eq 0
expect "binary installed executable" test -x "$BIN/sangkar"
expect "unit file written" test -f "$UNIT"
expect "unit ExecStart is absolute binary running daemon run" unit_has "ExecStart=\"$BIN/sangkar\" daemon run"
expect "unit SANGKAR_HOME is resolved registry" unit_has "Environment=\"SANGKAR_HOME=$XDG/sangkar\""
expect "unit restarts on failure" unit_has "Restart=on-failure"
expect "unit wanted by default.target" unit_has "WantedBy=default.target"
expect "daemon-reload runs before enable" before "systemctl --user daemon-reload" "systemctl --user enable $UNIT"
expect "unit enabled by absolute path" logged "systemctl --user enable $UNIT"
expect "service restarted after enable" before "systemctl --user enable $UNIT" "systemctl --user restart sangkar.service"
expect "linger enabled when off" logged "loginctl --no-ask-password enable-linger"
expect "service active after install" test -f "$TMP/active"

# 2. Linger already on: no enable-linger call.
new_case
export FAKE_LINGER=yes
run --bin-dir "$BIN"
expect "linger on: install exits 0" test "$rc" -eq 0
expect "linger on: enable-linger not called" absent "enable-linger"

# 3. enable-linger fails: warn, keep binary and service.
new_case
export FAKE_ENABLE_LINGER_RC=1
run --bin-dir "$BIN"
expect "linger failure: install still exits 0" test "$rc" -eq 0
expect "linger failure: warning names linger" grep -qi linger "$OUT"
expect "linger failure: binary kept" test -x "$BIN/sangkar"
expect "linger failure: unit kept" test -f "$UNIT"
expect "linger failure: service restarted" logged "systemctl --user restart sangkar.service"

# 4. --no-service: binary only, service and linger untouched.
new_case
run --bin-dir "$BIN" --no-service
expect "no-service: exits 0" test "$rc" -eq 0
expect "no-service: binary installed" test -x "$BIN/sangkar"
expect "no-service: no unit written" test ! -e "$UNIT"
expect "no-service: no service or linger call" quiet

# 5. --dry-run: nothing written, service and linger untouched.
new_case
run --bin-dir "$BIN" --dry-run
expect "dry-run: exits 0" test "$rc" -eq 0
expect "dry-run: no binary written" test ! -e "$BIN/sangkar"
expect "dry-run: no unit written" test ! -e "$UNIT"
expect "dry-run: no service or linger call" quiet

# 6. Checksum mismatch: nothing installed, no service or linger call.
new_case
printf '%064d  %s\n' 0 "$tarball" > "$FIX/SHA256SUMS"
run --bin-dir "$BIN"
expect "checksum mismatch: exits nonzero" test "$rc" -ne 0
expect "checksum mismatch: reported" grep -q "checksum mismatch" "$OUT"
expect "checksum mismatch: no binary" test ! -e "$BIN/sangkar"
expect "checksum mismatch: no unit" test ! -e "$UNIT"
expect "checksum mismatch: no service or linger call" quiet

# 7. One checksum file for two platforms: `checksum_for` picks the tarball's line by name, so the
# Windows zip's digest is never compared. That digest is 64 zeros, deliberately not the tarball's, and
# its line comes first, so a match by position rather than by name would fail this install.
new_case
printf '%064d  sangkar-%s-x86_64-pc-windows-msvc.zip\n%s  %s\n' 0 "$version" "$digest" "$tarball" > "$FIX/SHA256SUMS"
run --bin-dir "$BIN"
expect "two-platform sums: install exits 0" test "$rc" -eq 0
expect "two-platform sums: installed the tarball" grep -qF "installed $BIN/sangkar (sangkar $version)" "$OUT"
expect "two-platform sums: binary installed executable" test -x "$BIN/sangkar"
expect "two-platform sums: unit written" test -f "$UNIT"
expect "two-platform sums: service restarted" logged "systemctl --user restart sangkar.service"

# 8. No line for the tarball: the real digest is present, but under the other platform's name. A
# checksum file without that name is a refusal, not a match on a digest alone.
new_case
printf '%s  sangkar-%s-x86_64-pc-windows-msvc.zip\n' "$digest" "$version" > "$FIX/SHA256SUMS"
run --bin-dir "$BIN"
expect "missing entry: exits nonzero" test "$rc" -ne 0
expect "missing entry: names the missing line" grep -q 'has no line for' "$OUT"
expect "missing entry: no binary" test ! -e "$BIN/sangkar"
expect "missing entry: no unit" test ! -e "$UNIT"
expect "missing entry: no service or linger call" quiet

# Missing user bus and failed start are partial installs, not successes.
new_case
export FAKE_MANAGER_RC=1
run --bin-dir "$BIN"
expect "missing user manager: returns nonzero" test "$rc" -ne 0
expect "missing user manager: binary kept" test -x "$BIN/sangkar"
expect "missing user manager: no unit written" test ! -e "$UNIT"
expect "missing user manager: diagnostic" grep -q 'systemd user manager unavailable' "$OUT"

new_case
export FAKE_RESTART_RC=1
run --bin-dir "$BIN"
expect "failed service start: returns nonzero" test "$rc" -ne 0
expect "failed service start: points to journal" grep -q 'journalctl --user -u sangkar.service' "$OUT"
expect "failed service start: binary kept" test -x "$BIN/sangkar"
expect "failed service start: not active" test ! -e "$TMP/active"

# Uninstall with the same --bin-dir: disable --now, remove unit, reload, remove binary; keep registry and linger.
new_case
run --bin-dir "$BIN"
expect "uninstall precondition: unit installed" test -f "$UNIT"
mkdir -p "$XDG/sangkar" && printf '{}\n' > "$XDG/sangkar/sangkar.json"
: > "$LOG"
run --bin-dir "$BIN" --uninstall
expect "uninstall exits 0" test "$rc" -eq 0
expect "uninstall removes binary" test ! -e "$BIN/sangkar"
expect "uninstall removes unit" test ! -e "$UNIT"
expect "uninstall keeps registry" test -f "$XDG/sangkar/sangkar.json"
expect "uninstall disables --now before reload" before "systemctl --user disable --now sangkar.service" "systemctl --user daemon-reload"
expect "uninstall stops service" test ! -e "$TMP/active"
expect "uninstall leaves linger alone" absent "disable-linger"
expect "uninstall does not enable linger" absent "enable-linger"

printf '%d of %d checks failed\n' "$fails" "$tests"
[ "$fails" -eq 0 ]
