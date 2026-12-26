import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { useFakeSubmitTimers, useRealSubmitTimers } from './helpers/submit-verifier-clock.js';
import { bindCapacityTestClock } from './helpers/capacity-clock.js';
import { afterEach, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { typeAndSubmit } from '../src/submit-settle.js';
const FOOTER='  gpt-6.1-sol high · /owned/fixture';
let session: Session | undefined;
let restoreCapacityClock: (() => void) | undefined;
afterEach(async () => {
  try {
    if (session) {
      Object.assign(session, {ptyProcess: null, _muxSession: null});
      await session.stop(false);
      session = undefined;
    }
  } finally {
    restoreCapacityClock?.();
    vi.unstubAllEnvs();
    useRealSubmitTimers();
  }
});
it('holds every later capacity Enter after PlanMove pauses during initial confirmation',async()=>{
 useFakeSubmitTimers();vi.stubEnv('REVERIE_WORKER_SOCKET','/owned/inert/no-real-socket');
 restoreCapacityClock=bindCapacityTestClock();
 const keys:string[]=[];let screen=`› earlier request\n■ Selected model is at capacity. Please try a different model.\n›\n${FOOTER}`;let release:(()=>void)|undefined;
 const io={capture:()=>screen,typeText:async(text:string)=>{keys.push(text);screen=`› ${text}\n${FOOTER}`;},sleep:async()=>{if(keys.includes('initialEnter'))release??=session!.pauseCapacityRetry();},sendEnter:async()=>{keys.push('initialEnter');/* initial Enter is ignored; composer retains exact owned text */}};
 const registry = registeredMuxFixture({mode: 'codex', muxName:'reverie-owned-review',sessionId:'test-session-1',pid:42});
  const mux={ ...registry,capturePaneText:()=>screen,sendInput:vi.fn(async(_id:string,input:string,options:{requireEmptyComposer?:boolean}={})=>{
  if(input==='\r'){keys.push('lateVerifierEnter');return true;}
  return(await typeAndSubmit(io,input.replace(/\r/g,''),{glyph:'›',workingLine:'esc to interrupt'},'owned-control',options.requireEmptyComposer))!=='not-written';
 })};
 session=new Session({id:'test-session-1',workingDir:'/owned/fixture',mode:'codex',useMux:true,mux:mux as never,muxSession: registry.subject});
 (session as unknown as {_checkCapacityRetry(): void})._checkCapacityRetry();
 await vi.advanceTimersByTimeAsync(60_000);
 expect(release).toBeTypeOf('function');expect(session.composerHeldByMove).toBe(true);expect(keys).toEqual(['continue','initialEnter']);
 // Real Session._verifySubmitted + real SubmitVerifier owns this later timer.
 await vi.advanceTimersByTimeAsync(2100);
 expect(session.composerHeldByMove).toBe(true);
 expect(keys).toEqual(['continue','initialEnter']); // MUST NOT send an Enter after the hold.
});
