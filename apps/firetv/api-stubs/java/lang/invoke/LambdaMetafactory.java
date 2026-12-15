package java.lang.invoke;

/**
 * Compile-only stub for the API 25 check (build.sh); never in the app. javac
 * writes lambdas as calls to these; d8 turns them back into plain classes, so
 * Fire OS 6, which has no java.lang.invoke, never needs them.
 */
public final class LambdaMetafactory {
    public static CallSite metafactory(MethodHandles.Lookup caller, String name, MethodType type,
            MethodType erased, MethodHandle impl, MethodType instantiated) {
        return null;
    }

    public static CallSite altMetafactory(MethodHandles.Lookup caller, String name, MethodType type,
            Object... args) {
        return null;
    }
}
