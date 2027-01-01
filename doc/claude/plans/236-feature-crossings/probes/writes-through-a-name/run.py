"""`python3 run.py --interpret|--native LOFT [TEXT]` — run the programs of `gen.py` (from the folder that
holds `mx/`) with the leak check and strict stores on, and name each that answers wrong."""
import sys,os,subprocess,collections,concurrent.futures as cf
if '--help' in sys.argv: print(__doc__); sys.exit(0)
from gen import *
mode,B=sys.argv[1:3]; F=sys.argv[3] if len(sys.argv)>3 else ''
env=dict(os.environ,LOFT_NO_WARNINGS='1',LOFT_ERRORS='compact',LOFT_TIMEOUT='60',LOFT_LEAK_CHECK='1',LOFT_NATIVE_LEAK_CHECK='1',LOFT_STRICT_STORES='1')
def run(j):
    a,c=j; r=subprocess.run(['nice',B,mode,f'mx/{a}-{c}.loft'],env=env,stdin=subprocess.DEVNULL,capture_output=True); o=(r.stdout+r.stderr).decode(errors='replace')
    got=[l for l in o.split('\n') if l.startswith('=')]; w='=1 9 2=' if a[0]=='H' else expect(a,c)
    if not got: return a,c,'REFUSED',next((l for l in o.split('\n') if 'rror' in l),o[:100])[:140]
    bad=[l for l in o.split('\n') if 'not freed' in l or 'leak' in l.lower() or 'twice' in l]
    if got[0]!=w: return a,c,'WRONG',got[0]+' want '+w
    return a,c,'leak' if bad else 'ok',bad[0][:120] if bad else ''
J=[(a,c) for a in A for c in C]+[('H'+a,e) for a in HB for e in HE]; J=[j for j in J if F in '-'.join(j)]
with cf.ThreadPoolExecutor(4) as ex: R=list(ex.map(run,J))
print(dict(collections.Counter(r[2] for r in R)))
seen=set()
for r in R:
    if r[2]=='REFUSED':
        if r[1] not in seen: seen.add(r[1]); print(*r)
    elif r[2]!='ok': print(*r)
