#!/usr/bin/env bash
# The neutral OpenAI lane (lanes/README.md has the lane contract; lane.js does the work). Node comes from BB_NODE or the PATH.
exec "${BB_NODE:-node}" "$(dirname "$0")/lane.js"
