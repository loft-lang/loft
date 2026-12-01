import re,sys
USAGE = "slope_mkvar.py <unit.c> <out.c> <mode> — write a priced variant of an emitted C unit (bench/portal/analysis/refusals.md)"
if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    print(USAGE)
    sys.exit(0)
src,out,mode=sys.argv[1],sys.argv[2],sys.argv[3]   # mode: A (walk), B (walk+element)
L=open(src, encoding="utf-8").read().split('\n')
starts=[i for i,l in enumerate(L) if re.match(r'^static \S+ n_map_(get|set)_hex\w*__fr\(loft_cx \*cx.*\{$',l)]
nchg=0
for s in reversed(starts):
    e=s
    while L[e]!='}': e+=1
    body=L[s:e+1]
    txt='\n'.join(body)
    m=re.search(r'(v\d+_(?:gh|sh)_c) = loft_vec_get\(cx, (v\d+__vector_1), 32, (v\d+__walk_at_\d+)\);',txt)
    if not m: continue
    view,vec,at=m.groups()
    if mode in 'CGS': pass
    elif mode=='D':
     txt=txt.replace(m.group(0), m.group(0)+f' pa_w = loft_rec_ptr(cx, {view});')
     txt,k=re.subn(r'loft_get_int\(cx, '+view+r', (0|8|16)\)', r'loft_pa_i64(cx, pa_w, \1)',txt); assert k==3,k
    else:
     # header held before the walk
     txt,k=re.subn(r'(v\d+__walk_len_\d+) = loft_vec_len\(cx, '+vec+r'\);', r'h_w = loft_vh_of(cx, '+vec+r'); \1 = (loft_int) h_w.len;',txt); assert k==1
     txt=txt.replace(m.group(0), f'{view} = loft_vh_at_ref(cx, h_w, 32, {at}); pa_w = loft_vh_at_addr(cx, h_w, 32, {at});')
     txt,k=re.subn(r'loft_get_int\(cx, '+view+r', (0|8|16)\)', r'loft_pa_i64(cx, pa_w, \1)',txt); assert k==3,k
    decl='    loft_vh h_w; uint8_t *pa_w = 0; uint8_t *pa_e = 0; int lk_e = 0;'
    if mode in 'BCGSD':
        mm=re.search(r'(v\d+___ncc_1) = loft_vec_get\(cx, (t\d+), 56, (v\d+_idx)\);',txt)
        if mm and mode!='S':
            el=mm.group(1)
            txt=txt.replace(mm.group(0), mm.group(0)+f' pa_e = loft_rec_ptr(cx, {el});')
            txt,k=re.subn(r'loft_get_int\(cx, '+el+r', (\d+)\)', r'loft_pa_i64(cx, pa_e, \1)',txt); assert k==7,k
        mm=None if mode=='G' else re.search(r'(v\d+__vr_dst_\d+) = loft_vec_get_at\(cx, (t\d+), 56, (v\d+_idx), "bench.loft", 132\);',txt)
        if mm:
            el=mm.group(1)
            txt=txt.replace(mm.group(0), mm.group(0)+f' pa_e = loft_rec_ptr(cx, {el}); lk_e = loft_rec_locked(cx, {el});')
            txt,k=re.subn(r'loft_set_int_at\(cx, '+el+r', (\d+), (t\d+), "bench.loft", 132\);', r'loft_pa_set_at(cx, pa_e, lk_e, \1, &\2, sizeof(int64_t), '+el+r', "bench.loft", 132);',txt); assert k==7,k
    b=txt.split('\n'); b.insert(1,decl)
    L[s:e+1]=b; nchg+=1
    starts=[x+len(b)-len(body) if x>s else x for x in starts]
open(out,'w', encoding="utf-8").write('\n'.join(L))
print('changed',nchg)
