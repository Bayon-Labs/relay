`translate.jsonl` is trimmed from a real `claude -p --output-format stream-json --verbose`
run (Claude Code 2.1.335): the init line cut to a few fields, the `rate_limit_event`
line as printed, and the `result` line. `not_logged_in.jsonl` is hand-written in the
same shape.

`usage.jsonl` is the `result` line of a real `/usage` run, its report cut after the two limit lines.
