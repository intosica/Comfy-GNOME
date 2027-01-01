#!/usr/bin/env python3
"""Add a UI-format 'workflow' chunk to MMH3-HD sidecar PNGs that only have the API 'prompt'.
Template = any PNG in the same dir that already has both. Usage: embed_workflow.py <dir> [template.png]"""
import json,sys,glob,copy
from PIL import Image
from PIL.PngImagePlugin import PngInfo
d=sys.argv[1]
tpl=sys.argv[2] if len(sys.argv)>2 else "/media/montel/Elements/SD-AI/Gallery/output/YGO-DiX/2026-12-18/Yssification/video/MMH3-HD/YGO-DiX-MMH3-HD-17-40-10_1.png"
T=json.loads(Image.open(tpl).info['workflow'])
def build(p):
    w=copy.deepcopy(T); N={str(n['id']):n for n in w['nodes']}
    N['2']['widgets_values']=[p['2']['inputs']['image']]
    pr=p['14']['inputs']; N['14']['widgets_values'][:]=[3.0,pr['master'],pr.get('slots','[]'),pr.get('loop',''),pr.get('soundscape',''),pr.get('music','N/A')]
    N['16']['widgets_values'][0]=p['16']['inputs']['noise_seed']
    N['48']['widgets_values'][0]=p['48']['inputs']['seconds']
    l=p['13']['inputs']; N['13']['widgets_values']=[N['13']['widgets_values'][0],l['text'],l['loras']['__value__']]
    for k in ('151','152'):   # loop: last_frame wired to the first-frame scaler
        if 'last_frame' in p[k]['inputs']:
            src=p[k]['inputs']['last_frame'][0]; w['last_link_id']+=1; i=w['last_link_id']
            tn=N[k]; tn['inputs'].append({'name':'last_frame','type':'IMAGE','link':i})
            w['links'].append([i,int(src),0,int(k),len(tn['inputs'])-1,'IMAGE'])
            so=N[src]['outputs'][0]; so['links']=(so.get('links') or [])+[i]
    return w
n=0
for f in sorted(glob.glob(d+'/*.png')):
    im=Image.open(f)
    if 'workflow' in im.info or 'prompt' not in im.info: continue
    p=json.loads(im.info['prompt'])
    if '14' not in p or p['14']['class_type']!='Dydy_MMH3_Prompt': continue
    m=PngInfo(); m.add_text('prompt',im.info['prompt']); m.add_text('workflow',json.dumps(build(p)))
    im.save(f,pnginfo=m); n+=1; print('fixed',f)
print(n,'files')
