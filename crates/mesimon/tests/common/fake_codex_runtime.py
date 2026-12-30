#!/usr/bin/env python3
import json,os,select,signal,subprocess,sys,time,tty
from pathlib import Path
config=json.loads(Path(sys.argv[sys.argv.index('--config')+1]).read_text())
root=Path(__file__).parent
with (root/'runtime-launches.jsonl').open('a') as log:
    log.write(json.dumps(config)+'\n')
path=Path(config['snapshot_path']); control=Path(str(path)+'.control')
mailbox=path.with_suffix(f".{config['generation']:x}.input")
recipient_log=root/(config['session']+'.rpc')
paint_log=root/(config['session']+'.paint')
side_input=root/(config['session']+'.side-input')
receipt=None
held_request=None
thread=config['resume'] or ('synthetic-'+config['session'])
state={'state':'idle','stop_reason':'unknown'}; turn=None; sequence=1
last_turn=None; turn_number=0
prior=None; submits=0; steers=0; pending=b''; pasted=False; stopping=False
# Codex 0.163's `/plan` (T-847): typed, never pasted; the mode is then on the
# snapshot (the server's thread/settings/updated) and/or in the footer.
typed=b''; mode=None; plans=0
# Codex 0.172's `/new` in a git checkout (T-1623), with `codex_new` on the
# control: the pasted line stands in the box under its slash menu, its Enter
# asks where the new conversation runs, and that question's Enter switches
# to a new thread with no turn.
pasted_text=b''; new_step=None; new_threads=0
NEW_BOX='Synthetic provider fixture\r\n› /new  start a new chat during a conversation\r\n\r\n› /new\r\n\r\n  synthetic-model · /repo'
NEW_ASKS='Synthetic provider fixture\r\n  Where should the new conversation run?\r\n\r\n› 1. Use current Git worktree  Keep this directory\r\n  2. Create new Git worktree   Another checkout\r\n\r\n  enter select · esc back'
reveal=None
def stop(*_):
    global stopping
    stopping=True
signal.signal(signal.SIGTERM,stop)
tty.setcbreak(0)
def render(screen,cursor):
    global shown
    shown=(screen,cursor)
    print('\x1b[?25l\x1b[2J\x1b[3J\x1b[H'+screen,end='')
    if cursor is not None:
        x,y=cursor
        print(f'\x1b[{y+1};{x+1}H\x1b[?25h',end='')
    sys.stdout.flush()
print('\x1b[?2004h',end='')
try: initial=json.loads((root/'initial-screen.json').read_text())
except FileNotFoundError: initial={}
history=None; history_owner=None; rollout_written=False
if initial.get('deferred_rollout'):
    thread=config['resume'] or ('synthetic-'+str(config['generation']))
    history=str(root/(thread+'.jsonl'))
    if config['resume'] and not Path(history).exists():
        path.write_text(json.dumps(dict(session=config['session'],generation=config['generation'],
            sequence=1,heartbeat_ms=time.time_ns()//1000000,launch_phase='selection_pending',
            thread_id=None,turn_id=None,turn_number=0,state={'state':'unknown','reason':'observation_lost'},
            observation_hold=True,history_path=None,stopped=True)))
        sys.exit(0)
if initial.get('history_owner'):
    # A native executable holding the rollout below this runtime, like the
    # real app-server. The fixture selects tail as `executable`.
    history=str(root/(config['session']+'.jsonl'))
    Path(history).write_text('{}\n')
    history_owner=subprocess.Popen([config['executable'],'-f',history],stdout=subprocess.DEVNULL)
render(initial.get('screen','Synthetic provider fixture\r\n› \r\nanything the user wants'),initial.get('cursor',[2,1]))
def paint_input(data):
    text=data.decode().replace("\r","\n").replace("\n","\r\n  ")
    print("\x1b[2J\x1b[H› "+text+"\x1b7\r\n\r\n  synthetic-model · /repo\x1b8\x1b[?25h",end="",flush=True)
def plan_option(key,default):
    return instruction.get(key,initial.get(key,default))
instruction={}
while not stopping:
    try: instruction=json.loads(control.read_text())
    except (FileNotFoundError,ValueError): instruction={}
    if instruction!=prior:
        if instruction.get('select_thread') and config['resume'] == thread and history:
            thread=instruction['select_thread']
            history=str(root/(thread+'.jsonl'))
            turn=None; rollout_written=False
        if 'foreground' in instruction: thread=instruction['foreground']
        if 'state' in instruction: state=instruction['state']
        if 'mode' in instruction: mode=instruction['mode']
        if 'turn_id' in instruction: turn=instruction['turn_id']
        if 'screen' in instruction and instruction.get('hide_ms'):
            # A frame Codex is mid-way through drawing (T-907): the box is
            # whole and its cursor hidden until the frame ends.
            render(instruction['screen'],None)
            reveal=(time.monotonic()+instruction['hide_ms']/1000,instruction['screen'],instruction.get('cursor',[2,1]))
            (root/(config['session']+'.hidden')).write_text('1')
        elif 'screen' in instruction: render(instruction['screen'],instruction.get('cursor',[2,1]))
        elif "editor" in instruction:
            paint_input(instruction["editor"].encode())
        elif "state" in instruction:
            render(*shown)
        if 'barrier' in instruction:
            paint_log.write_text(instruction['barrier'])
        sequence+=1; prior=instruction
    if reveal and time.monotonic()>=reveal[0]:
        render(reveal[1],reveal[2]); reveal=None
    if initial.get('deferred_rollout') and turn and not rollout_written:
        Path(history).write_text('{}\n')
        rollout_written=True
    if turn and turn!=last_turn:
        last_turn=turn; turn_number+=1
    if instruction.get('bound_input') and instruction.get('consume_rpc') and mailbox.exists():
        request=json.loads(mailbox.read_text())
        mailbox.unlink()
        with recipient_log.open('a') as log:
            log.write(json.dumps(request)+'\n')
        held_request=request
        receipt={'id':request['id'],'outcome':'Pending'}
    if held_request is not None and not instruction.get('hold_receipt'):
        request,held_request=held_request,None
        action=request['action']
        if isinstance(action,dict) and 'Start' in action:
            turn='rpc-turn-'+request['id']
            state={'state':'running'}
            outcome={'Started':{'turn':turn,'client_message':request['id']}}
            sequence+=1
        elif isinstance(action,dict) and 'Shell' in action:
            outcome={'ShellCompleted':{'item':'shell-fixture'}}
        elif isinstance(action,dict) and 'Steer' in action:
            outcome='Refused' if instruction.get('miss_steer') else 'Steered'
        elif action=='Plan':
            outcome='Planning'
            mode='plan'
        else:
            outcome='Answered'
        receipt={'id':request['id'],'outcome':outcome}
        if outcome=='Refused':
            receipt['cause']='turn_ended_before_write'
    if instruction.get('publish',True):
        value={'session':config['session'],'generation':config['generation'],'sequence':sequence,
               'last_tool_ns':instruction.get('last_tool_ns',0),
               'heartbeat_ms':time.time_ns()//1000000,'thread_id':thread,'turn_id':turn,'turn_number':turn_number,'launch_phase':'selected',
               'state':state,'observation_hold':instruction.get('hold',False),'history_path':instruction.get('history_path',history),'stopped':False,
               'hold':instruction.get('hold_reasons'),'releases':instruction.get('releases',0),'last_release':instruction.get('last_release'),
               'steers':steers,
               'compactions':instruction.get('compactions',0),
               'compaction_completed':instruction.get('compaction_completed',False),
               'request':instruction.get('request'),'plan':instruction.get('plan'),'plan_key':instruction.get('plan_key'),
               'collaboration_mode':mode if plan_option('mode_on_snapshot',True) else None,
               'has_side_chats':instruction.get('has_side_chats',False),
               'bound_input':instruction.get('bound_input',False),'receipt':receipt}
        if initial.get('deferred_rollout'):
            value['thread_before_first_turn']=not rollout_written and config['resume']!=thread
        temporary=path.with_suffix('.tmp')
        if instruction.get('compacting'):
            value['compacting']=True
        temporary.write_text(json.dumps(value));temporary.replace(path)
    wait=0.1 if not reveal else max(0,min(0.1,reveal[0]-time.monotonic()))
    if select.select([sys.stdin],[],[],wait)[0]:
        data=os.read(0,65536)
        if not data: break
        with (root/(config['session']+'.input')).open('ab') as log: log.write(data)
        if instruction.get('side_focused'):
            with side_input.open('ab') as log: log.write(data)
        pending+=data
        while pending:
            if pending.startswith(b'\x1b[200~'):
                pasted=True;pasted_text=b'';pending=pending[6:];continue
            if pending.startswith(b'\x1b[201~'):
                pasted=False;pending=pending[6:]
                if instruction.get('codex_new') and pasted_text==b'/new':
                    new_step='box'; render(NEW_BOX,[6,3])
                # Codex 0.173 /clear in a worktree goes straight from the
                # composer to an empty conversation on a new foreground thread.
                elif instruction.get('local_slash') and pasted_text.startswith(b'/'):
                    new_step='local'
                    render('Synthetic provider fixture\r\n› '+pasted_text.decode()+'\r\n\r\n  synthetic-model · /repo',[len(pasted_text)+2,1])
                elif not instruction.get("side_focused") and not instruction.get("manual_paint"):
                    paint_input(pasted_text)
                continue
            if initial.get('hook_review') and shown[0]==initial['hook_review'] and pending.startswith(b'\x1b[B'):
                pending=pending[3:]
                render(shown[0].replace('› 1.', '  1.').replace('  2.', '› 2.'),None)
                continue
            # An arrow whole: left in `pending`, it and the Enter behind it
            # were read only with the next paste (T-2083).
            if pending[:3] in (b'\x1b[A',b'\x1b[B'):
                pending=pending[3:]
                continue
            if pending.startswith(b'\x1b') and len(pending)<6: break
            byte,pending=pending[:1],pending[1:]
            if pasted: pasted_text+=byte
            if byte in (b'\n',b'\r') and not pasted and new_step=='local':
                new_step=None
                if pasted_text==b'/clear' and not instruction.get('hold_clear'):
                    new_threads+=1
                    thread='synthetic-clear-'+str(new_threads)
                    turn=None
                    state={'state':'idle','stop_reason':'unknown'}
                    sequence+=1
                (root/(config['session']+'.slash-entered')).write_text(pasted_text.decode())
                render('Synthetic provider fixture\r\n› \r\nanything the user wants',[2,1])
                continue
            if byte in (b'\n',b'\r') and not pasted and new_step=='box':
                new_step='asks'; render(NEW_ASKS,None)
                (root/(config['session']+'.new-entered')).write_text('1')
                continue
            if byte in (b'\n',b'\r') and not pasted and new_step=='asks':
                new_step=None; new_threads+=1
                thread='synthetic-new-'+str(new_threads); turn=None; sequence+=1
                render('Synthetic provider fixture\r\n› \r\nanything the user wants',[2,1])
                (root/(config['session']+'.new-chosen')).write_text(str(new_threads))
                continue
            # A folder accept can lead straight to a second menu. Only
            # Enter on the selected Trust all row reaches the composer.
            folder='Trust this folder?' in shown[0]
            review=initial.get('hook_review') and 'Hooks need review' in shown[0]
            if byte in (b'\n',b'\r') and not pasted and (folder or review):
                if folder and initial.get('hook_review'):
                    render(initial['hook_review'],None)
                    continue
                if review and '› 2. Trust all and continue' not in shown[0]: continue
                typed=b''
                (root/(config['session']+'.trusted')).write_text('1')
                render('Synthetic provider fixture\r\n› \r\nanything the user wants',[2,1])
                continue
            if byte in (b'\n',b'\r') and not pasted and state.get('state')=='running':
                # Codex 0.163 sends an Enter mid-turn as a turn/steer; the
                # turn goes on and the box empties.
                submits+=1
                if instruction.get('steer_ack',True): steers+=1
                (root/(config['session']+'.submits')).write_text(str(submits))
                render(*shown)
                continue
            if not pasted and byte not in (b'\n',b'\r'):
                typed+=byte
                if typed==b"/plan": paint_input(typed)
            if byte in (b'\n',b'\r') and not pasted and typed.strip()==b'/plan':
                typed=b''; plans+=1
                render(*shown)
                (root/(config['session']+'.plans')).write_text(str(plans))
                if plan_option('plan_ack',True):
                    mode='plan'; sequence+=1
                    if plan_option('plan_footer',False):
                        render('Synthetic provider fixture\r\n› \r\nsynthetic-model · /repo Plan mode',[2,1])
                continue
            if byte in (b'\n',b'\r') and not pasted:
                typed=b''
                render(*shown)
                submits+=1
                if instruction.get('ack',True):
                    turn='synthetic-turn-'+str(submits);state={'state':'running'};sequence+=1
                (root/(config['session']+'.submits')).write_text(str(submits))
time.sleep(min(3,max(0,instruction.get("stop_delay",0))))
if history_owner:
    history_owner.terminate(); history_owner.wait(timeout=5)
if not instruction.get("stop_ack",True): os._exit(9)
value.update(stopped=True,sequence=sequence+1,heartbeat_ms=time.time_ns()//1000000)
value.pop('compacting',None)
temporary=path.with_suffix('.tmp');temporary.write_text(json.dumps(value));temporary.replace(path)
