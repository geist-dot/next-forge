"""NXC1 active-ticket reader. One owner pipe, restartable cursors, no background worker."""
import ctypes as c
import struct
import os
kernel=c.WinDLL("kernel32")
def us():
    t=c.c_uint64()
    kernel.GetSystemTimePreciseAsFileTime(c.byref(t))
    return (t.value-116444736000000000)//10
# One asynchronous directory read per connected owner. Only filename changes
# are watched. Appending telemetry never creates per-event notifications.
watch_api=c.WinDLL("kernel32",use_last_error=True)
watch_api.CreateFileW.restype=c.c_void_p
class Changes:
    def __init__(self,home):
        self.handle=None
        self.pending=False
        raw=watch_api.CreateFileW(c.c_wchar_p(str(home)),1,7,None,3,0x42000000,None)
        if raw in (None,c.c_void_p(-1).value):
            return
        self.handle=c.c_void_p(raw)
        self.buf=c.create_string_buffer(32768)
        self.ov=(c.c_size_t*5)() # OVERLAPPED with anonymous offsets, no event
        self.arm()
    def arm(self):
        c.memset(c.byref(self.ov),0,c.sizeof(self.ov))
        self.pending=bool(watch_api.ReadDirectoryChangesW(
            self.handle,self.buf,len(self.buf),False,1,None,c.byref(self.ov),None))
        if not self.pending:
            self.close()
    def poll(self):
        if not self.pending:
            return None
        count=c.c_uint32()
        ok=watch_api.GetOverlappedResult(self.handle,c.byref(self.ov),c.byref(count),False)
        if not ok and c.get_last_error()==996:
            return []
        self.pending=False
        if not ok:
            self.close()
            return None
        raw=self.buf.raw[:count.value]
        self.arm()
        if not raw or not self.pending:
            return None
        out=[]
        i=0
        while i+12<=len(raw):
            step,action,n=struct.unpack_from("<III",raw,i)
            if i+12+n>len(raw) or n%2:
                return None
            if action in (1,5):
                out.append(raw[i+12:i+12+n].decode("utf-16le","surrogatepass"))
            if not step:
                return out
            if step<n+12:
                return None
            i+=step
        return None
    def close(self):
        if self.handle:
            if self.pending:
                watch_api.CancelIoEx(self.handle,c.byref(self.ov))
                n=c.c_uint32()
                watch_api.GetOverlappedResult(self.handle,c.byref(self.ov),c.byref(n),True)
            watch_api.CloseHandle(self.handle)
            self.handle=None
            self.pending=False
    def __del__(self):
        self.close()

class Controller:
    def __init__(self,home,host,existing=()):
        self.home,self.host=home,host
        self.retired=set(existing)
        self.done_names={k+'.nxl' for k in self.retired}
        self.pos={}
        self.scan=0
        self.changes=Changes(home)
        self.full_scans=0
    def close(self):
        self.changes.close()
    def discover(self,name):
        if name.startswith('t-') and name.endswith('.nxl') and name not in self.done_names:
            self.pos.setdefault(name[:-4],0)
    def poll(self,force=False):
        now=us()
        changes=self.changes.poll()
        if force or not self.scan or (changes is None and
                (self.changes.pending or now-self.scan>=5000)) or now-self.scan>=5000000:
            with os.scandir(self.home) as directory:
                for entry in directory:
                    self.discover(entry.name)
            self.full_scans+=1
            self.scan=now
        elif changes:
            for name in changes:
                self.discover(name)
        entries=sorted(self.pos)
        for i in range(0,len(entries),32):
            batch=entries[i:i+32]
            closed={k for k in batch if (self.home/(k+'.metrics.json')).exists()}
            buf=b''.join(struct.pack('<BQ',8+len(k.encode()),self.pos[k])+k.encode() for k in batch)
            self.host.stdin.write(struct.pack('<4sII',b'NXC1',6,len(buf))+buf)
            self.host.stdin.flush()
            h,op,n=struct.unpack('<4sII',self.host.stdout.read(12))
            assert h==b'NXC1' and op==6 and n<=262272
            reply=self.host.stdout.read(n)
            at=us()
            offset=0
            for k in batch:
                size=struct.unpack_from('<I',reply,offset)[0]
                offset+=4
                for seq,cap,read,kind in struct.iter_unpack('<4Q',reply[offset:offset+size]):
                    assert seq==self.pos[k]+1
                    self.pos[k]+=1
                    yield k,seq,cap,read,at,kind
                offset+=size
                if k in closed and size<8192:
                    self.retired.add(k)
                    self.done_names.add(k+".nxl")
                    del self.pos[k]
            assert offset==n
