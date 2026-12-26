import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { bindCapacityTestClock } from './helpers/capacity-clock.js';
import {it,expect,vi} from 'vitest';
import {Session} from '../src/session.js';
import {typeAndSubmit} from '../src/submit-settle.js';

it('invariant: a plan-move capacity hold forbids the pending retry Enter after text settled',async()=>{
 vi.useFakeTimers();
 const restoreClock=bindCapacityTestClock();
 const footer='  gpt-6.1-sol high · /owned/fixture';
 let screen=`› earlier request\n■ Selected model is at capacity. Please try a different model.\n›\n${footer}`;
 let held=false,release:(()=>void)|undefined;
 const typed=vi.fn(),enterDuringHold=vi.fn();
 const io={capture:()=>screen,typeText:async(text:string)=>{typed(text);screen=`› ${text}\n${footer}`;},
  sleep:async()=>{if(!held){held=true;release=session.pauseCapacityRetry();}},
  sendEnter:async()=>{if(held)enterDuringHold();screen=`• Working (esc to interrupt)\n›\n${footer}`;}};
 const registry=registeredMuxFixture({mode: 'codex', muxName:'reverie-owned-review',sessionId:'owned-review',pid:42});
 const mux={...registry,capturePaneText:()=>screen,sendInput:async(_id:string,input:string,options:{requireEmptyComposer?:boolean})=>
  (await typeAndSubmit(io,input.replace(/\r/g,''),{glyph:'›',workingLine:'esc to interrupt'},'owned capacity control',options.requireEmptyComposer))!=='not-written'};
 const session=new Session({id:registry.subject.sessionId,workingDir:'/tmp',mode:'codex',useMux:true,mux:mux as never,
  muxSession:registry.subject});
 try{
  (session as unknown as {_checkCapacityRetry(): void})._checkCapacityRetry();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(typed).toHaveBeenCalledExactlyOnceWith('continue');expect(held).toBe(true);
  expect(enterDuringHold).not.toHaveBeenCalled();
 }finally{release?.();Object.assign(session,{ptyProcess:null,_muxSession:null});await session.stop(false);restoreClock();vi.useRealTimers();}
});

it('does not capture or type into a different pane when the original capacity timer fires', async () => {
  vi.useFakeTimers();
  const restoreClock = bindCapacityTestClock();
  const screen = '› earlier request\n■ Selected model is at capacity. Please try a different model.\n›\n  mock-model high · /owned/fixture';
  const registry = registeredMuxFixture({ mode: 'codex', muxName: 'reverie-old-pane', sessionId: 'old-pane', pid: 42 });
  const capture = vi.fn(() => screen);
  const send = vi.fn(async () => true);
  const mux = { ...registry, capturePaneText: capture, sendInput: send };
  const session = new Session({
    id: registry.subject.sessionId, workingDir: '/tmp', mode: 'codex', useMux: true,
    mux: mux as never, muxSession: registry.subject,
  });
  try {
    (session as unknown as { _checkCapacityRetry(): void })._checkCapacityRetry();
    expect(capture).toHaveBeenCalledOnce();
    Object.assign(registry.subject, { pid: 43 });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(capture).toHaveBeenCalledOnce();
    expect(send).not.toHaveBeenCalled();
  } finally {
    Object.assign(session, { ptyProcess: null, _muxSession: null });
    try {
      await session.stop(false);
    } finally {
      restoreClock();
      vi.useRealTimers();
    }
  }
});
