package app.reeflat.mobile;

import org.junit.Test;
import static org.junit.Assert.*;

public class LauncherLinkTest {
    @Test public void oneShotBoundToUserLeaseAndReply(){
        LauncherLink link=new LauncherLink();
        Object owner=new Object();
        String uri="https://example.org/";
        link.receipt(owner,"view",uri,1);
        assertThrows(IllegalArgumentException.class,()->link.consume(owner,"view",uri,2));
        for(String unsafe:new String[]{"file://host/a","data:text/plain,x","javascript:alert(1)","https://u@example.org/","https://?a","https://a:65536","https://a/%xy"}){
            link.gesture(owner,1);
            link.receipt(owner,"view",unsafe,10);
            assertThrows(IllegalArgumentException.class,()->link.consume(owner,"view",unsafe,11));
        }
        for(int i=0;i<5;i++){
            link.gesture(owner,1);
            link.receipt(owner,"view",uri,10);
            int scenario=i;
            if(i==4)link.reset();
            assertThrows(IllegalArgumentException.class,()->link.consume(scenario==0?new Object():owner,scenario==1?"other":"view",scenario==2?uri+"x":uri,scenario==3?5002:11));
        }
        link.gesture(owner,1);
        link.receipt(owner,"view",uri,10);
        assertEquals(uri,link.consume(owner,"view",uri,11));
        assertThrows(IllegalArgumentException.class,()->link.consume(owner,"view",uri,12));
    }
}
