import { DOCKER_PROVIDER_VIEW_ENV } from './docker-employee-provider-view-native.js';
import { dockerPlanGeneration, type DockerPlanGeneration } from './docker-plan-install-data.js';
/** Fixed credential observation. The provider's own status command runs on a private copy of the selected sign-in, so
 * what the client writes beside it (Codex's `tmp/arg0-*`, Claude's `.claude.json`) never enters the generation, whatever
 * client version or install path the laptop uses.
 * Only the actor's selected generation earns context; stdout is never account material. */
import { z } from 'zod';
export const DOCKER_PLAN_ACCOUNT_STATUS_PROGRAM = String.raw`
'use strict';
const cp=require('node:child_process');
const fs=require('node:fs');
const path=require('node:path');
const held=[];
function refuse(){throw Error('Selected account observation changed');}
function identity(s){return [s.dev,s.ino,s.uid,s.gid,s.mode].map(String).join(':');}
function fileStamp(s){return [identity(s),String(s.size),String(s.mtimeNs),String(s.ctimeNs),String(s.nlink)];}
function named(fd,name){return '/proc/self/fd/'+fd+'/'+name;}
function directory(p){
 const fd=fs.openSync(p,fs.constants.O_RDONLY|fs.constants.O_DIRECTORY|fs.constants.O_NOFOLLOW);held.push(fd);
 const stat=fs.fstatSync(fd,{bigint:true});if(!stat.isDirectory()||Number(stat.uid)!==process.getuid())refuse();
 return {fd,path:p,identity:identity(stat)};
}
function current(d){if(identity(fs.fstatSync(d.fd,{bigint:true}))!==d.identity||identity(fs.lstatSync(d.path,{bigint:true}))!==d.identity)refuse();}
function probeConfig(variable,credential){
 const p=process.env[variable];if(!p||!path.isAbsolute(p)||fs.realpathSync(p)!==p)refuse();
 const d=directory(p);if((Number(fs.fstatSync(d.fd).mode)&0o077)!==0)refuse();
 const file=named(d.fd,credential);
 const fd=fs.openSync(file,fs.constants.O_RDONLY|fs.constants.O_NOFOLLOW);held.push(fd);
 const stat=fs.fstatSync(fd,{bigint:true}), before=JSON.stringify(fileStamp(stat));
 if(!stat.isFile()||Number(stat.uid)!==process.getuid()||stat.nlink!==1n||
    stat.size<=0n||stat.size>131072n||(Number(stat.mode)&0o077)!==0)refuse();
 const bytes=Buffer.alloc(Number(stat.size));
 const check=()=>{current(d);if(JSON.stringify(fileStamp(fs.fstatSync(fd,{bigint:true})))!==before||
    JSON.stringify(fileStamp(fs.lstatSync(file,{bigint:true})))!==before)refuse();};
 try{
  if(fs.readSync(fd,bytes,0,bytes.length,0)!==bytes.length)refuse();
  check();
  const scratch=directory(fs.mkdtempSync('/tmp/reverie-account-probe-'));
  try{
   fs.writeFileSync(named(scratch.fd,credential),bytes,{flag:'wx',mode:0o600});
   return {scratch,check};
  }catch(e){current(scratch);fs.rmSync(scratch.path,{recursive:true});throw e;}
 }finally{bytes.fill(0);}
}
let probe;
try{
 const provider=process.argv[1];
 if(!['anthropic','openai'].includes(provider)||process.argv.length!==2)throw Error();
 const variable=provider==='anthropic'?'CLAUDE_CONFIG_DIR':'CODEX_HOME';
 probe=probeConfig(variable,provider==='anthropic'?'.credentials.json':'auth.json');
 const args=provider==='anthropic'?['auth','status','--json']:['login','status'];
 const env={...process.env,[variable]:probe.scratch.path};
 const result=cp.spawnSync(provider==='anthropic'?'claude':'codex',args,{env,encoding:'utf8',timeout:8000,maxBuffer:65536,windowsHide:true});
 if(result.error||result.signal||result.status!==0)throw Error();
 if(provider==='anthropic'){
  const value=JSON.parse(result.stdout);if(value?.loggedIn!==true||value.apiProvider!=='firstParty'||typeof value.authMethod!=='string'||!value.authMethod)throw Error();
 }else if(!/^Logged in(?:\s|$)/im.test(result.stdout+'\n'+result.stderr))throw Error();
 probe.check();
 current(probe.scratch);fs.rmSync(probe.scratch.path,{recursive:true});probe=undefined;
 process.stdout.write(JSON.stringify({version:1,purpose:'reverie-plan-account-status-v1',provider,authenticated:true})+'\n');
}catch{process.stderr.write('Native selected account status unconfirmed\n');process.exitCode=1;}
finally{
 if(probe)try{current(probe.scratch);fs.rmSync(probe.scratch.path,{recursive:true});}catch{process.exitCode=1;}
 for(const fd of held.reverse())try{fs.closeSync(fd);}catch{process.exitCode=1;}
}
`;
export const DockerPlanAccountStatus = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-plan-account-status-v1'),
    provider: z.enum(['anthropic', 'openai']),
    authenticated: z.literal(true),
  })
  .strict();

/** Pure fixed argv DATA. The caller separately proves the current target. */
export function dockerPlanAccountStatusArguments(input: DockerPlanGeneration): readonly string[] {
  const paths = dockerPlanGeneration(input);
  return [
    'exec',
    ...DOCKER_PROVIDER_VIEW_ENV,
    '--env',
    (input.provider === 'anthropic' ? 'CLAUDE_CONFIG_DIR=' : 'CODEX_HOME=') + paths.configDir,
    '--workdir',
    '/',
    input.containerId,
    '/opt/reverie-worker-client/bin/node',
    '--no-global-search-paths',
    '--no-addons',
    '--input-type=commonjs',
    '-e',
    DOCKER_PLAN_ACCOUNT_STATUS_PROGRAM,
    '--',
    input.provider,
  ];
}
