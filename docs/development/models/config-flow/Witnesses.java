import java.util.*;
import tlc2.tool.*;
import tlc2.tool.impl.FastTool;
import tlc2.util.FP64;
import tlc2.value.impl.*;
import util.SimpleFilenameToStream;

/** Enumerate the actual TLA+ successors to obtain replay witnesses for the review. */
class Witnesses {
    record Node(TLCState state, List<String> path) {}
    static String field(TLCState state, String key) {
        var input = (RecordValue) state.lookup("s");
        var value = input.select(new StringValue(key));
        return value instanceof StringValue text ? text.val.toString() : value.toString();
    }
    static String label(TLCState state) {
        String pc = field(state, "pc");
        return switch (pc) {
            case "observed" -> pc + "/" + field(state, "read");
            case "previewed" -> field(state, "binding").equals("file") ? pc : "bindingChanged";
            default -> pc;
        };
    }
    public static void main(String[] args) {
        FP64.Init(0);
        var tool = new FastTool("ConfigFlow", args[0], new SimpleFilenameToStream("."));
        var checks = tool.getInvariants();
        var names = tool.getInvNames();
        var queue = new ArrayDeque<Node>();
        var seen = new HashSet<String>();
        var witnesses = new TreeMap<String,String>();
        var transitions = new TreeMap<String,String>();
        var bad = new TreeMap<String,String>();
        String replacement = null;
        var initial = tool.getInitStates();
        if (initial.size() == 0) throw new IllegalStateException("empty Init");
        for (int i = 0; i < initial.size(); i++) queue.add(new Node(initial.elementAt(i), List.of()));
        while (!queue.isEmpty()) {
            var n = queue.remove();
            var st = n.state();
            if (!seen.add(st.toString())) continue;
            String path = String.join(" → ", n.path());
            for (int j = 0; j < checks.length; j++)
                if (!tool.isValid(checks[j], st)) bad.putIfAbsent(names[j], path);
            String pc = field(st,"pc");
            if (replacement == null && pc.equals("committed") && field(st,"neighbor").equals("changed")
                    && field(st,"launchBinding").equals("file")
                    && field(st,"launchCommand").equals(field(st,"previewCommand"))
                    && n.path().contains("ReplaceAfterLaunch"))
                replacement = path;
            if (Set.of("exit","detail","list").contains(pc)) {
                String key = String.join("/", pc, field(st,"mode"), field(st,"answer"),
                    field(st,"rc"), field(st,"read"), field(st,"message"));
                witnesses.putIfAbsent(key, path);
            }
            int successorCount = 0;
            for (var action : tool.getActions()) {
                var next = tool.getNextStates(action, st);
                for (int i = 0; i < next.size(); i++) {
                    successorCount++;
                    var to = next.elementAt(i);
                    String event = action.getName().toString();
                    if (event.equals("Decline")) event += "(" + field(to,"answer") + ")";
                    if (event.equals("InvalidInput") || event.equals("ChangeBeforeLaunch"))
                        event += "(" + field(to,"binding") + ")";
                    if (event.equals("RefuseHandoff")) event += "(" + field(to,"binding") + ")";
                    String edge = label(st) + "\t" + event + "\t" + label(to);
                    transitions.putIfAbsent(edge, path.isEmpty() ? event : path + " → " + event);
                    if (!seen.contains(to.toString())) {
                        var steps = new ArrayList<>(n.path());
                        steps.add(event);
                        queue.add(new Node(to, steps));
                    }
                }
            }
            if (successorCount == 0) bad.putIfAbsent("Deadlock", path);
        }
        System.out.println("STATES\t" + seen.size());
        transitions.forEach((edge,path) -> System.out.println("EDGE\t" + edge + "\t" + path));
        witnesses.forEach((key,path) -> System.out.println("WITNESS\t" + key + "\t" + path));
        if (replacement != null)
            System.out.println("SCENARIO\tPostLaunchReplacement\t" + replacement);
        bad.forEach((key,path) -> System.out.println("VIOLATION\t" + key + "\t" + path));
        System.out.println("INVARIANTS\t" + String.join(", ", names));
        if (!bad.isEmpty()) System.exit(1);
    }
}
