#!/usr/bin/env python3
"""Sends random command streams to a UCI engine.

Every `go` must be answered exactly once and every session must end cleanly.

    scripts/fuzz-uci.py <engine> [sessions] [seed]
"""
import random, subprocess, sys, threading, time
eng, n, seed = sys.argv[1], *(int(a) for a in (sys.argv[2:] + ['100', '1'][len(sys.argv) - 2:])[:2])
R = random.Random(seed)
P = [
    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
    "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
    "8/8/8/8/8/4k3/4p3/4K3 b - - 90 120",
    "r1bqk2r/pppp1ppp/2n2n2/4p3/1bB1P3/2N2N2/PPPP1PPP/R1BQK2R[Pn] w KQkq - 6 5",
    "rnbqkbnr/pppp1ppp/8/8/8/8/PPP1PPPP/RNBQKBNR w KQkq - 1+2 0 1",
    "rnbqkbnr/pppppppp/8/1PP2PP1/PPPPPPPP/PPPPPPPP/PPPPPPPP/PPPPPPPP w kq - 0 1",
    "8/8/8/8/8/8/krbnNBRK/qrbnNBRQ w - - 0 1",
]
V = ['chess','crazyhouse','kingofthehill','3check','antichess','atomic','horde','racingkings','bughouse','']
def num(): return str(R.choice([0,1,5,30,120,-1,-999,10**6,10**19,10**40,'x','']))
def junk(): return bytes(R.randrange(256) for _ in range(R.randrange(1,40))).replace(b'\n',b' ')
def cmd():
    k=R.randrange(16)
    if k<4: return ('position fen '+R.choice(P)).encode()
    if k==4: return b'position startpos moves '+R.choice([b'e2e4 e7e5 g1f3',b'e2e5',b'e2e4 e2e4',b'0000',b'a7a8q',b'e2e4 P@e5',b'e2e4 e7e5 N@f3'])
    if k==5: return b'position fen '+R.choice([b'8/8/8/8/8/8/8/8 w - - 0 1',b'7k/5Q2/6K1/8/8/8/8/8 b - - 0 1',b'R5k1/5ppp/8/8/8/8/8/6K1 b - - 0 1',b'KKKKKKKK/8/8/8/8/8/8/k7 w - - 0 1',b'///// w',b'8/8/8/8/8/k7/p7/K7 w - - 99 9999999999'])
    if k==6: return f"setoption name {R.choice(['Threads','MultiPV','Move Overhead'])} value {R.choice([0,1,2,3,7,-4,'x',''])}".encode()
    if k==7: return f"setoption name Hash value {R.choice([0,1,2,16,33,-4,'x',''])}".encode()
    if k==8 and R.random()<.3: return f'setoption name UCI_Variant value {R.choice(V)}'.encode()
    if k==8 and R.random()<.3: return b'setoption name Personality value '+R.choice([b'Ateed',b'Jinn',b'Almas',b'Shaheen',b'Salam',b'Hala',b'Sabik',b'nobody',b''])
    if k==8: return R.choice([b'ucinewgame',b'isready',b'uci',b'eval',b'debug on',b'setoption name Clear Hash',b'setoption name UCI_Chess960 value true',b'setoption name UCI_Chess960 value false',b'setoption name Ponder value true',b'ponderhit',b'stop'])
    if k==9: return junk()
    return None
def go():
    k=R.randrange(9)
    base=['go depth '+str(R.choice([0,1,3,6,-2])),'go nodes '+str(R.choice([0,1,500,5000])),'go movetime '+str(R.choice([0,1,15,-3])),
      f'go wtime {R.choice([0,1,50,300,-70])} btime {R.choice([0,1,50,300,-70])} winc {R.choice([0,5,-5])} binc 3 movestogo {R.choice([0,1,40,-1])}',
      'go infinite','go ponder wtime 60 btime 60','go mate '+str(R.choice([0,1,2]))+' depth 4','go searchmoves e2e4 a1a8 depth 3','go depth 3 '+num()][k]
    return base.encode(),k in(4,5)
bad=0; total=0
for s in range(n):
    p=subprocess.Popen([eng],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE); log=[]
    out=[]; t=threading.Thread(target=lambda:[out.append(l) for l in p.stdout],daemon=True); t.start()
    goes=0
    try:
        for _ in range(R.randrange(5,60)):
            c=cmd()
            if c is None:
                g,held=go(); goes+=1; log.append(g); p.stdin.write(g+b'\n'); p.stdin.flush()
                if R.random()<.5: time.sleep(R.random()*.03)
                if held: 
                    c=R.choice([b'stop',b'ponderhit',b'isready']); log.append(c); p.stdin.write(c+b'\n')
            else:
                if b'go' in c.split(): continue
                log.append(c); p.stdin.write(c+b'\n')
            p.stdin.flush()
        if R.random()<.7: p.stdin.write(b'quit\n')
        p.stdin.close()
    except BrokenPipeError: log.append(b'<pipe closed>')
    try: code=p.wait(20)
    except subprocess.TimeoutExpired: p.kill(); code='hang'
    t.join(5); err=p.stderr.read()
    best=sum(l.startswith(b'bestmove') for l in out); total+=goes
    if code!=0 or best!=goes or err:
        bad+=1
        if bad<4: print('session',s,'code',code,'go',goes,'bestmove',best,err[:300],log[-12:])
print(f'{n} sessions, {total} searches, {bad} faulty')
sys.exit(bad > 0)
