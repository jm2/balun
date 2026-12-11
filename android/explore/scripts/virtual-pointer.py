#!/usr/bin/env python3
"""Print Android `uinput` commands for a virtual mouse (id 1) and touchpad (id 2).
  scripts/virtual-pointer.py <step>... | adb shell uinput -
Steps: home  move:DX,DY  wheel:N  swipe:DY[,hold]  tap2  wait:MS
swipe DY > 0 means the fingers move down the pad; `,hold` pauses before lifting, so no fling."""
import json, sys
out=[]
def w(o): out.append(json.dumps(o))
def inj(i,*e): w({"id":i,"command":"inject","events":list(e)})
def wait(i,ms): w({"id":i,"command":"delay","duration":ms})
w({"id":1,"command":"register","name":"Balun Test Mouse","vid":0x18d1,"pid":0x1111,"bus":"usb","configuration":[
 {"type":"UI_SET_EVBIT","data":["EV_KEY","EV_REL"]},{"type":"UI_SET_KEYBIT","data":["BTN_LEFT","BTN_RIGHT","BTN_MIDDLE"]},
 {"type":"UI_SET_RELBIT","data":["REL_X","REL_Y","REL_WHEEL"]}]})
def a(c,mx,res=0): return {"code":c,"info":{"value":0,"minimum":0,"maximum":mx,"fuzz":0,"flat":0,"resolution":res}}
w({"id":2,"command":"register","name":"Balun Test Touchpad","vid":0x18d1,"pid":0x2222,"bus":"usb","configuration":[
 {"type":"UI_SET_EVBIT","data":["EV_KEY","EV_ABS"]},
 {"type":"UI_SET_KEYBIT","data":["BTN_LEFT","BTN_TOUCH","BTN_TOOL_FINGER","BTN_TOOL_DOUBLETAP","BTN_TOOL_TRIPLETAP","BTN_TOOL_QUADTAP","BTN_TOOL_QUINTTAP"]},
 {"type":"UI_SET_ABSBIT","data":["ABS_X","ABS_Y","ABS_PRESSURE","ABS_MT_SLOT","ABS_MT_TRACKING_ID","ABS_MT_POSITION_X","ABS_MT_POSITION_Y","ABS_MT_PRESSURE","ABS_MT_TOUCH_MAJOR"]},
 {"type":"UI_SET_PROPBIT","data":["INPUT_PROP_POINTER","INPUT_PROP_BUTTONPAD"]}],
 "abs_info":[a("ABS_X",4000,32),a("ABS_Y",2500,32),a("ABS_PRESSURE",255),a("ABS_MT_SLOT",4),a("ABS_MT_TRACKING_ID",65535),
  a("ABS_MT_POSITION_X",4000,32),a("ABS_MT_POSITION_Y",2500,32),a("ABS_MT_PRESSURE",255),a("ABS_MT_TOUCH_MAJOR",255)]})
wait(1,2500); wait(2,2500)
tid=100
def pad(ms,*e): inj(2,*e,"EV_SYN","SYN_REPORT",0); wait(2,ms)
def fingers(x1,x2,y,new=False):
    global tid; e=[]
    for s,x in ((0,x1),(1,x2)):
        e+=["EV_ABS","ABS_MT_SLOT",s]
        if new: tid+=1; e+=["EV_ABS","ABS_MT_TRACKING_ID",tid,"EV_ABS","ABS_MT_PRESSURE",60,"EV_ABS","ABS_MT_TOUCH_MAJOR",60]
        e+=["EV_ABS","ABS_MT_POSITION_X",x,"EV_ABS","ABS_MT_POSITION_Y",y]
    if new: e+=["EV_KEY","BTN_TOUCH",1,"EV_KEY","BTN_TOOL_DOUBLETAP",1]
    return e+["EV_ABS","ABS_X",x1,"EV_ABS","ABS_Y",y,"EV_ABS","ABS_PRESSURE",60]
def lift(): pad(10,"EV_ABS","ABS_MT_SLOT",0,"EV_ABS","ABS_MT_TRACKING_ID",-1,"EV_ABS","ABS_MT_SLOT",1,"EV_ABS","ABS_MT_TRACKING_ID",-1,
    "EV_KEY","BTN_TOUCH",0,"EV_KEY","BTN_TOOL_DOUBLETAP",0,"EV_ABS","ABS_PRESSURE",0)
for st in sys.argv[1:]:
    k,_,v=st.partition(":")
    if k=="wait": wait(1,int(v)); wait(2,int(v))
    elif k in("home","move"):
        dx,dy=(-6000,-6000) if k=="home" else map(int,v.split(","))
        n=max(abs(dx),abs(dy))//4 or 1
        if k=="home": n=60
        for i in range(n):
            sx=round(dx*(i+1)/n)-round(dx*i/n); sy=round(dy*(i+1)/n)-round(dy*i/n)
            inj(1,"EV_REL","REL_X",sx,"EV_REL","REL_Y",sy,"EV_SYN","SYN_REPORT",0); wait(1,8)
        t=n*8+50; wait(2,t); wait(1,50)
    elif k=="wheel":
        n=int(v)
        for _ in range(abs(n)): inj(1,"EV_REL","REL_WHEEL",1 if n>0 else -1,"EV_SYN","SYN_REPORT",0); wait(1,120)
        wait(2,abs(n)*120)
    elif k=="swipe":
        d,_,h=v.partition(","); d=int(d); y0=1250-d//2; n=24
        pad(12,*fingers(1500,2300,y0,True))
        for i in range(1,n+1): pad(12,*fingers(1500,2300,y0+d*i//n))
        t=12*(n+1)+10
        if h: 
            for _ in range(25): pad(12,*fingers(1500,2300,y0+d))
            t+=300
        lift(); wait(1,t)
    elif k=="tap2":
        pad(12,*fingers(1500,2300,1250,True))
        for j in range(10): pad(12,*fingers(1500,2300,1250+(j%2)))
        lift(); wait(1,150)
wait(1,400); wait(2,400)
print("\n".join(out))
