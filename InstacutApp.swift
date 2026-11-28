import SwiftUI
import UniformTypeIdentifiers

struct KeyframeItem: Identifiable {
    let id = UUID()
    let line: String
}

struct RecentProject: Identifiable, Equatable {
    let id = UUID()
    let modified: String
    let name: String
    let path: String
}

@MainActor
class InstacutViewModel: ObservableObject {
    @Published var videoURL: URL?
    @Published var projectURL: URL?
    @Published var outputURL: URL?
    @Published var preSeconds: Double = 1.0
    @Published var postSeconds: Double = 1.0
    @Published var reproject360: Bool = false
    @Published var statusLog: String = "Select an Insta360 video (.mp4 or .insv) to begin."
    @Published var keyframes: [KeyframeItem] = []
    @Published var recentProjects: [RecentProject] = []
    @Published var isRunning: Bool = false
    @Published var resolvedMediaLabel: String?

    private var binaryURL: URL {
        // Points directly to Instacut.app/Contents/MacOS/instacut
        let macOSDir = Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS")
        let bundled = macOSDir.appendingPathComponent("instacut")
        if FileManager.default.fileExists(atPath: bundled.path) {
            return bundled
        }
        return URL(fileURLWithPath: FileManager.default.currentDirectoryPath + "/target/release/instacut")
    }

    func selectVideo() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.mpeg4Movie, UTType(filenameExtension: "insv") ?? .movie]
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url {
            videoURL = url
            outputURL = url.deletingLastPathComponent()
                .appendingPathComponent("\(url.deletingPathExtension().lastPathComponent)_highlights.mp4")
            inspectKeyframes()
        }
    }

    func loadRecentProjects() {
        let execURL = binaryURL
        Task.detached {
            let process = Process()
            process.executableURL = execURL
            process.arguments = ["--list-projects"]
            var env = ProcessInfo.processInfo.environment
            env["PATH"] = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
            process.environment = env

            let pipe = Pipe()
            process.standardOutput = pipe
            process.standardError = Pipe()

            do {
                try process.run()
                process.waitUntilExit()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                let output = String(data: data, encoding: .utf8) ?? ""
                let projects = output.split(whereSeparator: \.isNewline).compactMap { line -> RecentProject? in
                    let parts = line.split(separator: "\t", omittingEmptySubsequences: false).map(String.init)
                    guard parts.count >= 4 else { return nil }
                    return RecentProject(modified: parts[1], name: parts[2], path: parts[3])
                }
                await MainActor.run {
                    self.recentProjects = projects
                    if projects.isEmpty {
                        self.statusLog = output.trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                }
            } catch {
                await MainActor.run {
                    self.statusLog = "Failed to list Studio projects: \(error.localizedDescription)"
                }
            }
        }
    }

    func selectRecentProject(_ project: RecentProject) {
        projectURL = URL(fileURLWithPath: project.path)
        videoURL = nil
        outputURL = nil
        resolvedMediaLabel = nil
        inspectKeyframes()
    }

    func selectProject() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [
            UTType(filenameExtension: "insprj") ?? .json,
            UTType(filenameExtension: "insproj") ?? .json
        ]
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url {
            projectURL = url
            inspectKeyframes()
        }
    }

    func inspectKeyframes() {
        guard videoURL != nil || projectURL != nil else { return }
        var args = ["--inspect"]
        if let video = videoURL {
            args.insert(video.path, at: 0)
        }
        if let proj = projectURL {
            args += ["--project", proj.path]
        }
        runInstacut(args: args, isExport: false)
    }

    func exportHighlights() {
        guard videoURL != nil || projectURL != nil else { return }
        var args = [
            "--pre", String(format: "%.2f", preSeconds),
            "--post", String(format: "%.2f", postSeconds)
        ]
        if let video = videoURL {
            args.insert(video.path, at: 0)
        }
        if let out = outputURL {
            args += ["--output", out.path]
        }
        if let proj = projectURL {
            args += ["--project", proj.path]
        }
        if reproject360 {
            args.append("--reproject-360")
        }
        runInstacut(args: args, isExport: true)
    }

    func cutStudioProject() {
        guard let proj = projectURL else { return }
        let args = [
            "--project", proj.path,
            "--pre", String(format: "%.2f", preSeconds),
            "--post", String(format: "%.2f", postSeconds),
            "--cut-project",
            "--open-studio"
        ]
        runInstacut(args: args, isExport: false)
    }

    private func adoptResolvedVideo(from output: String) {
        guard videoURL == nil else { return }
        let prefix = "Using video file: "
        let paths = output.components(separatedBy: .newlines)
            .filter { $0.hasPrefix(prefix) }
            .map { line -> String in
                var p = String(line.dropFirst(prefix.count))
                if let r = p.range(of: " (", options: .backwards) { p = String(p[..<r.lowerBound]) }
                return p
            }
        guard let first = paths.first else { return }
        // Multi-clip projects: let the CLI handle all videos; just show a label.
        resolvedMediaLabel = paths.count == 1
            ? URL(fileURLWithPath: first).lastPathComponent
            : "\(paths.count) videos from project"
    }

    private func runInstacut(args: [String], isExport: Bool) {
        isRunning = true
        statusLog = isExport ? "Slicing and stitching highlights with VideoToolbox..." : "Scanning for .insprj keyframes..."
        let execURL = binaryURL

        Task.detached {
            let process = Process()
            process.executableURL = execURL
            process.arguments = args

            var env = ProcessInfo.processInfo.environment
            env["PATH"] = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
            process.environment = env

            let pipe = Pipe()
            process.standardOutput = pipe
            process.standardError = pipe

            do {
                try process.run()
                process.waitUntilExit()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                let output = String(data: data, encoding: .utf8) ?? ""

                await MainActor.run {
                    self.isRunning = false
                    self.statusLog = output.trimmingCharacters(in: .whitespacesAndNewlines)
                    self.adoptResolvedVideo(from: output)
                    if !isExport {
                        let lines = output.components(separatedBy: .newlines)
                            .filter { $0.contains("t=") }
                        self.keyframes = lines.map { KeyframeItem(line: $0) }
                    } else if process.terminationStatus == 0, let out = self.outputURL {
                        NSWorkspace.shared.activateFileViewerSelecting([out])
                    }
                }
            } catch {
                await MainActor.run {
                    self.isRunning = false
                    self.statusLog = "Failed to run instacut: \(error.localizedDescription)"
                }
            }
        }
    }
}

struct ContentView: View {
    @StateObject private var vm = InstacutViewModel()

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("instacut")
                .font(.title2).bold()

            GroupBox("Input Files") {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Media:")
                            .frame(width: 65, alignment: .leading)
                        Text(vm.videoURL?.lastPathComponent ?? vm.resolvedMediaLabel ?? (vm.projectURL != nil ? "From project" : "None selected"))
                            .foregroundColor(.secondary)
                            .lineLimit(1)
                        Spacer()
                        Button("Choose Video...") { vm.selectVideo() }
                    }

                    HStack {
                        Text("Project:")
                            .frame(width: 65, alignment: .leading)
                        Text(vm.projectURL?.lastPathComponent ?? "Auto-detect (.insprj)")
                            .foregroundColor(.secondary)
                            .lineLimit(1)
                        Spacer()
                        Button("Override .insprj...") { vm.selectProject() }
                    }
                }
                .padding(6)
            }

            GroupBox("Recent Studio Projects") {
                if vm.recentProjects.isEmpty {
                    Text("No Insta360 Studio projects found.")
                        .foregroundColor(.secondary)
                        .padding(6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    List(vm.recentProjects) { project in
                        Button {
                            vm.selectRecentProject(project)
                        } label: {
                            HStack {
                                Text(project.name)
                                    .lineLimit(1)
                                Spacer()
                                Text(project.modified)
                                    .foregroundColor(.secondary)
                                    .font(.system(.caption, design: .monospaced))
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(
                            vm.projectURL?.path == project.path
                                ? Color.accentColor.opacity(0.18)
                                : Color.clear
                        )
                    }
                    .frame(height: 150)
                }
            }

            GroupBox("Cut Settings") {
                HStack(spacing: 20) {
                    Stepper("Before: \(vm.preSeconds, specifier: "%.1f")s", value: $vm.preSeconds, in: 0.2...10.0, step: 0.5)
                    Stepper("After: \(vm.postSeconds, specifier: "%.1f")s", value: $vm.postSeconds, in: 0.2...10.0, step: 0.5)
                    Toggle("v360 Angle Reproject", isOn: $vm.reproject360)
                }
                .padding(6)
            }

            GroupBox("Detected Highlights (\(vm.keyframes.count))") {
                List(vm.keyframes) { item in
                    Text(item.line)
                        .font(.system(.caption, design: .monospaced))
                }
                .frame(height: 130)
            }

            ScrollView {
                Text(vm.statusLog)
                    .font(.system(.caption, design: .monospaced))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(6)
            }
            .frame(height: 75)
            .background(Color(NSColor.textBackgroundColor))
            .cornerRadius(6)

            HStack {
                Spacer()
                if vm.isRunning {
                    ProgressView().scaleEffect(0.7)
                }
                Button("Export Stitched MP4") {
                    vm.exportHighlights()
                }
                .disabled((vm.videoURL == nil && vm.projectURL == nil) || vm.isRunning)
                Button("Cut Studio Project") {
                    vm.cutStudioProject()
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.projectURL == nil || vm.isRunning)
            }
        }
        .padding(18)
        .frame(width: 540, height: 640)
        .onAppear { vm.loadRecentProjects() }
    }
}

@main
struct InstacutApp: App {
    var body: some Scene {
        WindowGroup {
            ContentView()
        }
        .windowResizability(.contentSize)
    }
}