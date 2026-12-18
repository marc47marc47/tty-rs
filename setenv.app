#!/usr/bin/env bash
# Source this file: source ./setenv.app
tty_rs_shell_home="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
export TTY_RS_HOME="$tty_rs_shell_home"
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) export TTY_RS_HOME="$(cygpath -m "$tty_rs_shell_home")";;
esac
export PATH="$tty_rs_shell_home/bin:$PATH"
export TTY_RS_TMP="$TTY_RS_HOME/tmp"
export TMPDIR="$tty_rs_shell_home/tmp"
mkdir -p "$TTY_RS_HOME"/{bin,etc,data,test,tmp,logs}
