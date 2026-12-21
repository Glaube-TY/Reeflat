package app.reeflat.mobile;

import java.net.URI;

final class LauncherLink {
    private long pressed=-1;
    private Object owner;
    private String surface,uri;
    private boolean issued;

    void reset(){
        owner=null;
        pressed=-1;
        uri=surface=null;
        issued=false;
    }

    void gesture(Object lease,long now){
        reset();
        owner=lease;
        pressed=now;
    }

    void receipt(Object lease,String source,String target,long now){
        if(!issued&&lease==owner&&pressed>=0&&now>=pressed&&now-pressed<=5000){
            issued=true;
            surface=source;
            uri=target;
        }
    }

    String consume(Object lease,String source,String target,long now){
        boolean match=owner!=null&&lease==owner&&source!=null&&!source.isEmpty()&&source.equals(surface)&&target!=null&&target.equals(uri)&&now>=pressed&&now-pressed<=5000;
        reset();
        if(!match||target.length()>8192)throw new IllegalArgumentException();
        URI url=URI.create(target);
        if(!("https".equalsIgnoreCase(url.getScheme())||"http".equalsIgnoreCase(url.getScheme()))||url.getHost()==null||url.getUserInfo()!=null||url.getPort()==0||url.getPort()>65535)throw new IllegalArgumentException();
        return target;
    }
}
