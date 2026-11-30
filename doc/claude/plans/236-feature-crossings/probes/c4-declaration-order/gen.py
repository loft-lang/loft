# Generate both orders of each cell: python3 gen.py batch1.txt <outdir>; then scripts/probe-matrix <outdir> --backend both
import sys,os,re
src,out=sys.argv[1],sys.argv[2]
os.makedirs(out,exist_ok=True)
for blk in open(src).read().split("=== ")[1:]:
    name,rest=blk.split("\n",1)
    head,rest=rest.split("--- ITEM\n",1)
    item,use=rest.split("--- USE\n",1)
    hdr=f"// @FR-F-Order probe (@PLN236 C4) — {name}\n"+head
    for order,body in (("above",item+use),("below",use+item)):
        if name.startswith("z99") and order=="above": continue
        open(f"{out}/{name}-{order}.loft","w").write(hdr+body)
print(len(os.listdir(out)),"cells")
