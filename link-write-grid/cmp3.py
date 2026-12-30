import collections,sys
S='/home/jurjens/.cache/tmp/claude-1000/s/756867250642/scratchpad/b2/lg2/v/'
A,B,M=sys.argv[1:4]
def rd(f): return {l.split('\t')[0]:l.rstrip('\n').split('\t')[1] for l in open(S+f+'.tsv')}
for k in sys.argv[4]:
    try: a,b=rd(f'{A}-{M}-{k}'),rd(f'{B}-{M}-{k}')
    except FileNotFoundError: continue
    c=collections.defaultdict(list); up=0; stop=[]
    for n in a:
        x,y=a[n].split()[0],b[n].split()[0]
        if x=='RIGHT' and y!='RIGHT': c[(n.rsplit('-',1)[1],y)].append(n.rsplit('-',1)[0])
        elif x!='RIGHT' and y in('RIGHT','REFUSED'): up+=1
        if y=='DAMAGE' and x!='DAMAGE' or 'stop' in b[n] and 'stop' not in a[n]: stop.append((n,a[n][:12],b[n][:50]))
    print(k,'now good',up,'right->',sum(map(len,c.values())),'new damage',len(stop))
    for x,v in sorted(c.items()): print('  ',x,len(v),' '.join(v[:14]))
    if '-s' in sys.argv: print('   ',*stop[:30],sep='\n    ')
