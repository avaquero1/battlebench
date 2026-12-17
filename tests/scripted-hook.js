#!/usr/bin/env node
'use strict';
// A scripted hook for tests/hook.rs (the runner's hook interface, lanes/README.md "The hook"). BB_TEST_HOOK names a
// JSON file {"precheck": [answers], "meter": [answers], "hold": [answers]}: the n-th call of an event gets the n-th
// answer (the last one again after the list ends; none: {}). Every call is logged to BB_TEST_HOOK.log: the event, its
// input, and which variables the runner gave it.
const fs = require('fs');
const event = process.argv[2];
const f = process.env.BB_TEST_HOOK;
const input = JSON.parse(fs.readFileSync(0, 'utf8') || '{}');
const script = JSON.parse(fs.readFileSync(f, 'utf8'));
const log = `${f}.log`;
const n = fs.existsSync(log) ? fs.readFileSync(log, 'utf8').split('\n').filter((l) => l && JSON.parse(l).event === event).length : 0;
const list = script[event] || [];
const answer = list.length ? list[Math.min(n, list.length - 1)] : {};
const env = Object.keys(process.env).filter((k) => k.startsWith('BB_') || k.includes('TOKEN') || k.includes('KEY')).sort();
fs.appendFileSync(log, JSON.stringify({ event, n, input, env, answer }) + '\n');
console.log(JSON.stringify(answer));
