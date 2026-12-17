'use strict';
// Inside the model's box: the box has no network, only its own loopback. Claude Code wants an http:// base URL, so
// this listens on 127.0.0.1:PORT in the box and pipes every connection to the proxy's unix socket (/run/proxy/proxy.sock),
// which is the box's only way out. Usage: node bridge.js PORT SOCKET
const net = require('net');
const [port, sock] = process.argv.slice(2);
net.createServer((c) => {
    const u = net.connect(sock);
    c.pipe(u); u.pipe(c);
    const end = () => { c.destroy(); u.destroy(); };
    c.on('error', end); u.on('error', end); c.on('close', end); u.on('close', end);
}).listen(+port, '127.0.0.1');
