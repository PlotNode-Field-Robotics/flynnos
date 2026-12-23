package com.flynnos.tv;

/** Run by build.sh. No test library: a failed check throws and stops the build. */
public final class PageGateTest {
    public static void main(String[] args) {
        PageGate g = new PageGate();
        g.asked(null, "http://one.test/a");
        g.started("http://one.test/a");
        check(g.answers("http://one.test/a"), "its own finish answers");

        g.asked("http://one.test/a", "http://two.test/b");
        check(!g.answers("http://one.test/a"), "a late finish of the page before does not");
        g.started("about:blank");
        check(!g.answers("about:blank"), "about:blank does not");
        g.started("http://two.test/b");
        check(!g.answers("about:blank"), "a late about:blank does not");
        check(g.answers("http://two.test/moved"), "a redirected page answers");

        g.asked("http://two.test/b", "http://two.test/b#part");
        check(g.answers("http://two.test/b#part"), "a jump within the page answers without starting");
    }

    private static void check(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }
}
