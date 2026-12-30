#!/bin/sh
if [ "$1" = "--version" ]; then
  cat "$(dirname "$0")/hermes.version"
  exit 0
fi
state="$PWD/.fake-hermes"
mkdir -p "$state"
n=0
while [ -e "$state/args.$n" ]; do n=$((n + 1)); done
printf '%s\0' "$@" > "$state/args.$n"
date +%s%N > "$state/started.$n"
sleeper=""
trap 'date +%s%N > "$state/ended.$n"; [ -z "$sleeper" ] || kill "$sleeper"' EXIT
if [ -e "$state/pid" ] && kill -0 "$(cat "$state/pid")" 2> /dev/null; then
  echo yes > "$state/overlap"
fi
printf '%s' "${HERMES_YOLO_MODE:-unset}" > "$state/yolo_env.$n"
prompt="$(cat)"
printf '%s' "$prompt" > "$state/prompt.$n"

resume=""
options=""
while [ $# -gt 0 ]; do
  case "$1" in
    --resume) resume="$2"; shift 2 ;;
    --provider | -m | --reasoning | --in) options="$options $1=$2"; shift 2 ;;
    --yolo) options="$options --yolo"; shift ;;
    *) shift ;;
  esac
done

result() {
  printf '{"type":"result","session_id":"%s","exit_code":%s,"text":"%s","tokens":{"input":%s,"output":%s,"total":%s,"cache_read":%s,"cache_write":0},"duration_ms":1500%s,"timestamp":2}\n' \
    "$1" "$2" "$3" "$4" "$5" "$(($4 + $5))" "$6" "$7"
  printf '\nsession_id: %s\n' "$1" >&2
  exit "$2"
}

until_stopped() {
  while [ ! -e "$state/stopping" ]; do sleep 0.02; done
}

echo '{"type":"system","subtype":"init","model":"qwen4","session_id":"","timestamp":1}'

case "$prompt" in
  *HANG_BEFORE_SESSION*) echo $$ > "$state/pid"; exec sleep 30 ;;
  *FAIL_BEFORE_SESSION*)
    echo $$ > "$state/pid"
    case "$prompt" in *ONCE_STOPPED*) until_stopped ;; esac
    result "" 1 "" 0 0 0 ',"error":"no server"' ;;
  *SESSION_COMES_LATE*) echo $$ > "$state/pid"; sleep 1.5 ;;
esac

if [ -n "$resume" ]; then
  if [ ! -e "$state/session.$resume" ]; then
    result "" 1 "" 0 0 0 ",\"error\":\"No session found matching '$resume'. Use 'hermes sessions list' to see available sessions.\""
  fi
  if [ "$(cat "$state/session.$resume")" != "$options" ]; then
    result "" 2 "" 0 0 0 ',"error":"Resume retains gateway session policy; creation overrides are unsupported on resume. --reasoning differs from this session'"'"'s launch: resume without it."'
  fi
  sid="$resume"
else
  sid="local-$n"
  printf '%s' "$options" > "$state/session.$sid"
fi
case "$prompt" in *BAD_BYTES_ON_STDERR*) printf 'warning: \377\376\n' >&2 ;; esac
date +%s%N > "$state/session_at"
echo "Session: $sid" >&2

hang() {
  echo $$ > "$state/pid"
  sleep 30 > /dev/null 2>&1 &
  sleeper=$!
  wait "$sleeper"
}

case "$prompt" in
  *CRASH_AFTER_SESSION*)
    echo $$ > "$state/pid"
    case "$prompt" in *ONCE_STOPPED*) until_stopped ;; esac
    exit 1 ;;
  *HANG_AFTER_SESSION* | *HANG_IN_TOOL* | *HANG_COMPACTED* | *SESSION_COMES_LATE* | *TEXT_ONCE_STOPPED* | \
    *BAD_BYTES_ON_STDERR* | *STEADY_NOISE*)
    noise=""
    trap 'date +%s%N > "$state/signal_at"; [ -z "$noise" ] || { kill "$noise"; echo; }; echo "Detached; accepted work continues at the gateway." >&2; result "$ending" 130 "" 0 0 0 ""' INT
    ending="$sid"
    case "$prompt" in
      *HANG_IN_TOOL*)
        echo '{"type":"tool_use","name":"terminal","tool_call_id":"h1","input":{"command":"sleep 15"},"timestamp":1}' ;;
      *TEXT_ONCE_STOPPED*)
        echo $$ > "$state/pid"
        until_stopped
        echo '{"type":"text","text":"Working.","timestamp":1}' ;;
      *STEADY_NOISE*)
        yes '{"type":"later_event"}' &
        noise=$! ;;
      *HANG_COMPACTED*)
        echo '{"type":"text","text":"Working.","timestamp":1}'
        ending="$sid-next"
        cp "$state/session.$sid" "$state/session.$ending" ;;
    esac
    hang ;;
  *HANG_DEAF*)
    trap '' INT
    echo $$ > "$state/pid"
    exec sleep 30 ;;
esac

calls=1
[ -e "$state/calls.$sid" ] && calls=$(($(cat "$state/calls.$sid") + 1))
case "$prompt" in *GATEWAY_RESTARTED*) calls=1 ;; esac
case "$prompt" in *THREE_CALLS*) calls=$((calls + 2)) ;; esac
printf '%s' "$calls" > "$state/calls.$sid"
input=$((calls * 1000))
output=$((calls * 10))
cached=$((calls * 7))

case "$prompt" in
  *TAKES_A_MOMENT*) sleep 0.4 ;;
  *COLD_LOAD*) while [ ! -e "$state/loaded" ]; do sleep 0.02; done ;;
esac

case "$prompt" in
  *TWO_TOOLS*)
    cat <<'JSON'
{"type":"text","text":"Looking. ","timestamp":1}
{"type":"tool_use","name":"terminal","tool_call_id":"c1","input":{"command":"ls one"},"timestamp":1}
{"type":"tool_use","name":"terminal","tool_call_id":"c2","input":{"command":"ls two"},"timestamp":1}
{"type":"tool_result","name":"terminal","tool_call_id":"c2","output":"{\"output\": \"two files\", \"exit_code\": 0, \"error\": null}","duration_ms":4,"is_error":false,"timestamp":1}
{"type":"tool_result","name":"terminal","tool_call_id":"c1","output":"{\"output\": \"one file\", \"exit_code\": 0, \"error\": null}","duration_ms":5,"is_error":false,"timestamp":1}
{"type":"text","text":"\n\nDone.","timestamp":1}
JSON
    result "$sid" 0 "Done." "$input" "$output" "$cached" "" ;;
  *DENIED*)
    cat <<'JSON'
{"type":"tool_use","name":"terminal","tool_call_id":"d1","input":{"command":"rm -rf /tmp/x"},"timestamp":1}
{"type":"tool_result","name":"terminal","tool_call_id":"d1","output":"{\"output\": \"\", \"exit_code\": -1, \"error\": \"BLOCKED: Command flagged as dangerous (delete in root path) but single-query mode (-q) runs without a user present to approve it. Find an alternative approach that avoids this command.\", \"status\": \"blocked\"}","duration_ms":94,"is_error":true,"timestamp":1}
{"type":"text","text":"\n\nIt was denied.","timestamp":1}
JSON
    result "$sid" 0 "It was denied." "$input" "$output" "$cached" "" ;;
  *WRITE_FILE*)
    cat <<'JSON'
{"type":"tool_use","name":"write_file","tool_call_id":"call_6b34d8453","input":{"path":"/work/lab/note.txt","content":"SCENARIO_B_OK"},"timestamp":1}
{"type":"tool_result","name":"write_file","tool_call_id":"call_6b34d8453","output":"{\"bytes_written\": 13, \"dirs_created\": true, \"verified\": true, \"lint\": {\"status\": \"skipped\", \"message\": \"No linter for .txt files\"}, \"resolved_path\": \"/work/lab/note.txt\", \"files_modified\": [\"/work/lab/note.txt\"]}","duration_ms":4,"is_error":false,"timestamp":1}
{"type":"text","text":"\n\n","timestamp":1}
{"type":"text","text":"\nDONE\n\nAll set.","timestamp":1}
JSON
    result "$sid" 0 "DONE" "$input" "$output" "$cached" "" ;;
  *REPLAY_GAP*)
    cat <<'JSON'
{"type":"text","text":"Checking first.","timestamp":1}
{"type":"tool_use","name":"read_file","tool_call_id":"g1","input":{"path":"a.txt"},"timestamp":1}
{"type":"tool_result","name":"read_file","tool_call_id":"g1","output":"a","duration_ms":4,"is_error":false,"timestamp":1}
{"type":"text","text":"\n\nThe answer","timestamp":1}
JSON
    result "$sid" 0 "The answer is 42." "$input" "$output" "$cached" ',"replay_gap":true' ;;
  *COMPACTED*)
    next="$sid-next"
    cp "$state/session.$sid" "$state/session.$next"
    cp "$state/calls.$sid" "$state/calls.$next"
    echo '{"type":"text","text":"Compacted.","timestamp":1}'
    result "$next" 0 "Compacted." "$input" "$output" "$cached" "" ;;
  *TEXT_THEN_ERROR*)
    echo '{"type":"text","text":"Half an answer","timestamp":1}'
    result "$sid" 1 "" "$input" "$output" "$cached" ',"error":"model server went away: permission denied"' ;;
  *TEXT_THEN_EXIT_1*)
    echo '{"type":"text","text":"Half an answer","timestamp":1}'
    result "$sid" 1 "Half an answer" "$input" "$output" "$cached" "" ;;
  *EXIT_3*) result "$sid" 3 "" 0 0 0 ',"error":"Input required; detached without cancelling."' ;;
  *EXIT_130*) result "$sid" 130 "" 0 0 0 "" ;;
  *NO_RESULT*)
    echo '{"type":"text","text":"Half an answer","timestamp":1}'
    exit 0 ;;
  *CRASH*)
    echo '{"type":"text","text":"Half an answer","timestamp":1}'
    echo "Traceback: it broke" >&2
    exit 1 ;;
  *MALFORMED*)
    printf 'not json\n{"type":"text"\n[1,2]\n{"type":"text","text":5}\n{"type":"tool_use"}\n{"type":"later_event","text":"x"}\n\377\376\n'
    ;;
esac

echo '{"type":"text","text":"Hello ","timestamp":1}'
echo '{"type":"text","text":"there.","timestamp":1}'
result "$sid" 0 "Hello there." "$input" "$output" "$cached" ""
