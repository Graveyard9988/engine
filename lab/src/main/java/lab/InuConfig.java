package desu.inugram;
public class InuConfig {
 public static class Flag {
    private volatile Boolean v=false;
    public Boolean getValue(){return v;}
    public void setValue(Boolean val){v=val;}
 }
 public static final Flag NAVIGATION_DRAWER=new Flag(), BOTTOM_TABS_HIDE=new Flag(), BOTTOM_TABS_V2=new Flag(), BOTTOM_TABS_HIDE_TOP_SEARCH=new Flag();
}
