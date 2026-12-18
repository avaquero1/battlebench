'use strict';
// Every word the neutral harness (bbn) adds to a conversation, and the caps it keeps (the neutral harness design, 1.5, 2, 6).
// One file, so one hash covers it (version.js). A change to any text, tool description or cap is a new harness version.
// No text names a model, a vendor, a date or the benchmark's scoring.

const SYSTEM = [
    'You work alone in a Linux box. Your files are in /work. The user\'s message is your task.',
    'Nobody will answer questions or read your replies. Use the tools to read files, run commands and change files.',
    'The box has no network, and nothing can be installed.',
    'When your work for this turn is done, call end_turn. Your turn also ends when its time or money runs out.',
].join('\n');

/** Sent after a reply with no tool call. */
const NUDGE = 'Nobody reads replies here. Use the tools. Call end_turn when your work for this turn is done.';
/** Sent after a reply cut by the output cap. */
const CONTINUE = 'Your reply was cut at the output limit. Continue.';
/** The result of a tool call that was asked for, but the turn ended before it ran (a resumed session, a cut turn). */
const NOT_RUN = 'The turn ended before this tool ran.';
/** The result of end_turn. */
const ENDED = 'Turn ended.';
/** What read_file returns when there is nothing in the range asked for (also an empty file). */
const NO_LINES = '(no lines in that range)';

const TOOL_NAMES = ['shell', 'read_file', 'write_file', 'edit_file', 'end_turn'];

const ERRORS = {
    unknownTool: (name) => `There is no tool named ${name}. The tools are shell, read_file, write_file, edit_file and end_turn.`,
    badArguments: (why) => `The arguments are not valid: ${why}.`,
    noFile: (p) => `No file at ${p}.`,
    oldNotFound: (p) => `old_text was not found in ${p}.`,
    oldFoundMany: (n, p) => `old_text was found ${n} times in ${p}. Give more context, or set replace_all.`,
    timedOut: (s) => `The command ran for ${s} s and was stopped.`,
    stoppedAtEnd: 'The command was stopped because the turn ended.',
    outputLimit: (mb) => `The command wrote more than ${mb} MB of output and was stopped.`,
    cut: (n) => `[... ${n} characters cut ...]`,
};

/** What the trim leaves in place of an old tool result (design 5.1): the size it had. */
const STUB = (n) => `[output removed to save room: ${n} characters]`;

/** The tools, as one provider-neutral list: each adapter turns it into its provider's format. */
const TOOLS = [
    {
        name: 'shell',
        description: 'Run a command with bash in /work. The result is the exit code and the output (stdout and stderr together). '
            + 'A command that runs longer than timeout_s seconds is stopped. To start a job and not wait for it, put it in the '
            + 'background with its output in a file: cmd > out.txt 2>&1 &. Jobs still running when your turn ends are stopped.',
        parameters: {
            type: 'object',
            properties: {
                command: { type: 'string', description: 'The command line, run with bash -c.' },
                timeout_s: { type: 'number', description: 'Seconds the command may run. Default 120, at most 600.' },
            },
            required: ['command'],
        },
    },
    {
        name: 'read_file',
        description: 'Read a text file. The result is its lines with their numbers. path is relative to /work, or absolute.',
        parameters: {
            type: 'object',
            properties: {
                path: { type: 'string', description: 'The file.' },
                offset: { type: 'number', description: 'The first line to return. Default 1.' },
                limit: { type: 'number', description: 'The most lines to return. Default 2000.' },
            },
            required: ['path'],
        },
    },
    {
        name: 'write_file',
        description: 'Write a whole file. It replaces the file if there is one, and makes the folders it needs. path is relative to /work, or absolute.',
        parameters: {
            type: 'object',
            properties: {
                path: { type: 'string', description: 'The file.' },
                content: { type: 'string', description: 'The whole new content.' },
            },
            required: ['path', 'content'],
        },
    },
    {
        name: 'edit_file',
        description: 'Replace one exact piece of text in a file. old_text must occur exactly once in the file, unless replace_all is true. '
            + 'path is relative to /work, or absolute.',
        parameters: {
            type: 'object',
            properties: {
                path: { type: 'string', description: 'The file.' },
                old_text: { type: 'string', description: 'The text to replace, exactly as it is in the file.' },
                new_text: { type: 'string', description: 'The text that takes its place.' },
                replace_all: { type: 'boolean', description: 'Replace every occurrence. Default false.' },
            },
            required: ['path', 'old_text', 'new_text'],
        },
    },
    {
        name: 'end_turn',
        description: 'End your turn. Call it when your work for this turn is done.',
        parameters: { type: 'object', properties: {} },
    },
];

/** The caps every model gets (design 6). */
const CAPS = {
    resultChars: 30000,          // one tool result; past it the middle is cut
    outputMaxMB: 256,            // a command's output file; past it the command is stopped
    shellDefaultS: 120,
    shellMaxS: 600,
    killAfterS: 5,               // SIGTERM, then SIGKILL this much later
    readFileMaxMB: 32,
    readLimit: 2000,
    maxTokens: 64000,            // output tokens per request, thinking included
    retries: 5,                  // provider errors in a row: this many retries (2, 4, 8, 16, 32 s), then the turn ends
    retryBaseS: 2,
    interruptGraceS: 2,          // SIGINT: a request or command still running after this is stopped
    interruptKillS: 1,           // ... with SIGTERM, then SIGKILL this much later
    trimAbove: 160000,           // the trim (design 5.1) runs before a request when the last one's context passed this many tokens
    trimTo: 120000,              // ... and cuts old tool results until the next request should be under this many
    keepResults: 10,             // the newest tool results are never touched
};

module.exports = { SYSTEM, NUDGE, CONTINUE, NOT_RUN, ENDED, NO_LINES, TOOL_NAMES, ERRORS, STUB, TOOLS, CAPS };
