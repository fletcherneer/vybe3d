// Dumps every function's decompiled C, plus defined strings, to <outdir>/<program>/.
// @category vybe3d
import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.listing.Data;
import ghidra.program.model.listing.Function;
import java.io.File;
import java.io.PrintWriter;

public class ExportDecompiled extends GhidraScript {
    @Override
    public void run() throws Exception {
        String[] args = getScriptArgs();
        File dir = new File(args.length > 0 ? args[0] : "out", currentProgram.getName().replace(' ', '_'));
        dir.mkdirs();
        DecompInterface d = new DecompInterface();
        d.openProgram(currentProgram);
        int n = 0;
        try (PrintWriter w = new PrintWriter(new File(dir, "decompiled.c"))) {
            for (Function f : currentProgram.getFunctionManager().getFunctions(true)) {
                if (monitor.isCancelled()) break;
                DecompileResults r = d.decompileFunction(f, 60, monitor);
                w.println("// ==== " + f.getName() + " @ " + f.getEntryPoint());
                w.println(r.decompileCompleted() ? r.getDecompiledFunction().getC() : "// decompile failed: " + r.getErrorMessage());
                n++;
            }
        }
        try (PrintWriter w = new PrintWriter(new File(dir, "strings.txt"))) {
            for (Data s : currentProgram.getListing().getDefinedData(true)) {
                if (s.hasStringValue()) w.println(s.getAddress() + "\t" + s.getDefaultValueRepresentation());
            }
        }
        println("Exported " + n + " functions to " + dir);
    }
}
