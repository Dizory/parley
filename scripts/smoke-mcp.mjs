const [binary]=process.argv.slice(2);
import { spawnSync } from 'node:child_process';
import assert from 'node:assert/strict';
assert.ok(binary, 'Pass the Parley executable path');
const input=[
  {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'smoke',version:'1'}}},
  {method:'notifications/initialized'},
  {id:2,method:'tools/list'},
  {id:3,method:'tools/call',params:{name:'parley_read',arguments:{reference:'invalid'}}}
].map(x=>JSON.stringify({jsonrpc:'2.0',...x})+'\n').join('');
const child=spawnSync(binary,['--mcp'],{input,encoding:'utf8',timeout:15000,windowsHide:true});
assert.equal(child.status,0,child.error?.message);
const [init,list,rejected]=child.stdout.trim().split(/\r?\n/).map(s=>JSON.parse(s));
assert.equal(init.result.serverInfo.name,'parley-inbox');
assert.deepEqual(list.result.tools.map(tool=>tool.name),['parley_read']);
assert.equal(rejected.result.isError,true);
console.log('MCP stdio smoke passed');
