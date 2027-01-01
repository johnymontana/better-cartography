"""The agent local-only guard (#41, #42) fails on each planted violation and passes a clean tree."""
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).parents[1] / "check-agent-local-only.sh"
AGENT = Path("app/Packages/CartoAgent")
SOURCES = AGENT / "Sources/CartoAgent"


class AgentLocalOnlyGuardTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ("Providers", "Conversation", "Store", "Catalog", "Probe", "Testing", "Install"):
            (self.root / SOURCES / name).mkdir(parents=True)
        (self.root / "app/Sources/Document").mkdir(parents=True)
        self.write(SOURCES / "Providers/Provider.swift", "import FoundationModels\nimport MLXFoundationModels\n")
        # The release installer (#42): Install/ may download outside #if DEBUG.
        self.write(SOURCES / "Install/HubTransport.swift",
                   "import HuggingFace\nstruct HubTransport { let hub: HubClient }\n// downloadFile URLSession\n")
        self.write(SOURCES / "Install/ModelInstaller.swift", "final class ModelInstaller {}\nactor ModelManagement {}\n")
        self.write(SOURCES / "Install/ModelFetch.swift", "#if DEBUG\nenum ModelFetch { let m: ModelManagement }\n#endif\n")
        self.write(SOURCES / "Probe/ProviderProbe.swift",
                   "#if DEBUG\nlet x = ModelFetch.self\nlet m = try ModelManagement.live(unload: { _ in })\n#endif\n")
        self.write(SOURCES / "Catalog/ModelCatalog.swift", "struct ModelCatalog { static func shipped() {} }\n")
        self.write(SOURCES / "Testing/FakeTransport.swift", "final class FakeTransport: ModelTransport {}\n")
        self.write(SOURCES / "Providers/Tokenizer.swift",
                   "import Tokenizers\nlet t = try await AutoTokenizer.from(modelFolder: directory)\n")
        self.write(AGENT / "Package.swift",
                   '// MLXHuggingFace is deliberately not a dependency.\n'
                   '.package(url: "https://github.com/ml-explore/mlx-swift-lm", exact: "3.32.3")\n')
        self.write(Path("app/project.yml"), "packages:\n  CartoAgent:\n    path: Packages/CartoAgent\n")
        self.write(Path("app/Sources/Document/MapDocument.swift"),
                   "import CartoAgent\nlet management = try ModelManagement.live(unload: { _ in })\n")

    def write(self, relative, text):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def run_guard(self):
        return subprocess.run([str(SCRIPT), str(self.root)], capture_output=True, text=True)

    def assert_fails(self, needle):
        result = self.run_guard()
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(needle, result.stderr)

    def test_clean_tree_passes_and_install_may_download(self):
        result = self.run_guard()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("ok", result.stdout)

    def test_model_free_admission_has_neither_models_nor_network(self):
        path = Path("app/Packages/CartoResources/Sources/CartoResources/Host.swift")
        for text in ("import MLX", "import CartoAgent", "import FoundationModels", "import Network"):
            with self.subTest(text=text):
                self.write(path, text + "\n")
                self.assert_fails(str(path))

    def test_private_cloud_compute_in_a_provider_fails(self):
        self.write(SOURCES / "Providers/Cloud.swift", "let model = PrivateCloudComputeLanguageModel()\n")
        self.assert_fails("Providers/Cloud.swift")

    def test_anthropic_in_the_app_fails(self):
        self.write(Path("app/Sources/Document/Chat.swift"), "import AnthropicLanguageModel\n")
        self.assert_fails("app/Sources/Document/Chat.swift")

    def test_hub_download_in_the_store_fails(self):
        self.write(SOURCES / "Store/Fetch.swift", "try await hub.downloadSnapshot(of: repo)\n")
        self.assert_fails("Store/Fetch.swift")

    def test_huggingface_import_outside_install_fails(self):
        self.write(SOURCES / "Conversation/Handoff.swift", "import HuggingFace\n")
        self.assert_fails("Conversation/Handoff.swift")

    def test_url_session_in_the_probe_fails(self):
        self.write(SOURCES / "Probe/Probe.swift", "let session = URLSession.shared\n")
        self.assert_fails("Probe/Probe.swift")

    def test_anthropic_package_url_fails(self):
        self.write(AGENT / "Package.swift",
                   '.package(url: "https://github.com/anthropics/anthropic-swift-sdk", from: "1.0.0")\n')
        self.assert_fails("Package.swift")

    def test_anthropic_package_in_project_yml_fails(self):
        self.write(Path("app/project.yml"), "packages:\n  cloud:\n    url: https://github.com/example/Anthropic-Kit\n")
        self.assert_fails("app/project.yml")

    def test_each_download_or_network_spelling_outside_install_fails(self):
        planted = {
            "Providers/A.swift": "let model = PrivateCloudComputeLanguageModel()\n",
            "Providers/B.swift": "let useCase = SystemLanguageModel.UseCase.privateCloudComputeGeneral\n",
            "Providers/C.swift": "let m = PrivateCloudComputeModel.default\n",
            "Store/D.swift": "import Hub\n",
            "Store/E.swift": "let api = HubApi()\n",
            "Store/F.swift": "let url = try await api.snapshot(from: repo)\n",
            "Providers/G.swift": 'let t = try await AutoTokenizer.from(pretrained: "org/model")\n',
            "Providers/H.swift": "let d = #hubDownloader()\n",
            "Conversation/I.swift": "import Network\n",
            "Conversation/J.swift": "let c = NWConnection(host: h, port: p, using: .tcp)\n",
            "Probe/K.swift": "var r = URLRequest(url: u)\n",
            "Testing/L.swift": "import MLXHuggingFace\n",
            "Testing/M.swift": "@preconcurrency import Hub\n",
        }
        for name, text in planted.items():
            with self.subTest(name=name):
                self.write(SOURCES / name, text)
                self.assert_fails(name)
                (self.root / SOURCES / name).unlink()
        self.assertEqual(self.run_guard().returncode, 0)

    def test_a_similar_import_name_passes(self):
        self.write(SOURCES / "Providers/Ok.swift", "import HubbleKit\nimport NetworkExtras\n")
        result = self.run_guard()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_model_fetch_outside_install_and_probe_fails(self):
        self.write(SOURCES / "Providers/Prepare.swift", "_ = try await ModelFetch.prepare([], into: store) { _, _ in }\n")
        self.assert_fails("Providers/Prepare.swift")

    def test_model_fetch_in_the_app_fails(self):
        self.write(Path("app/Sources/Document/Prepare.swift"), "_ = ModelFetch.self\n")
        self.assert_fails("app/Sources/Document/Prepare.swift")

    def test_model_fetch_outside_debug_fails(self):
        self.write(SOURCES / "Install/ModelFetch.swift", "enum ModelFetch {}\n")
        self.assert_fails("Install/ModelFetch.swift")

    def test_release_install_code_outside_debug_passes(self):
        self.write(SOURCES / "Install/OfflineBundleImporter.swift", "struct OfflineBundleImporter {}\n")
        result = self.run_guard()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_cloud_model_spellings_in_install_fail(self):
        planted = {
            "Install/A.swift": "let model = PrivateCloudComputeLanguageModel()\n",
            "Install/B.swift": "let useCase = SystemLanguageModel.UseCase.privateCloudComputeGeneral\n",
            "Install/C.swift": "import AnthropicLanguageModel\n",
            "Install/D.swift": "// falls back to anthropic\n",
        }
        for name, text in planted.items():
            with self.subTest(name=name):
                self.write(SOURCES / name, text)
                self.assert_fails(name)
                (self.root / SOURCES / name).unlink()
        self.assertEqual(self.run_guard().returncode, 0)

    def test_installer_types_outside_install_probe_and_app_fail(self):
        planted = {
            "Providers/A.swift": "let i = ModelInstaller(store: s, transport: t)\n",
            "Conversation/B.swift": "let m: ModelManagement? = nil\n",
            "Store/C.swift": "_ = OfflineBundleImporter.self\n",
            "Catalog/D.swift": "let t = HubTransport(store: s)\n",
            "Testing/E.swift": "// drives ModelInstaller\n",
            "Host/F.swift": "let facade: ModelManagement? = nil\n",
            "Headless/G.swift": "let facade = ModelManagement.self\n",
        }
        for name, text in planted.items():
            with self.subTest(name=name):
                self.write(SOURCES / name, text)
                self.assert_fails(name)
                (self.root / SOURCES / name).unlink()
        self.assertEqual(self.run_guard().returncode, 0)

    def test_download_spelling_in_the_catalog_fails(self):
        self.write(SOURCES / "Catalog/Fetch.swift", "let session = URLSession.shared\n")
        self.assert_fails("Catalog/Fetch.swift")

    def test_mlx_huggingface_product_in_package_swift_fails(self):
        self.write(AGENT / "Package.swift",
                   '.product(name: "MLXHuggingFace", package: "mlx-swift-lm"),\n')
        self.assert_fails("Package.swift")

    def test_mlx_huggingface_product_in_project_yml_fails(self):
        self.write(Path("app/project.yml"),
                   "# MLXHuggingFace: not used\ndependencies:\n  - package: mlx-swift-lm\n    product: MLXHuggingFace\n")
        self.assert_fails("app/project.yml")

    def test_an_unreviewed_source_directory_fails(self):
        self.write(SOURCES / "Remote/Client.swift", "struct Client {}\n")
        self.assert_fails("Remote")

    def test_ios_network_and_inference_boundaries(self):
        planted = {
            "app/iOS/Reader/Sources/A.swift": "import WebKit",
            "app/iOS/Reader/Sources/B.swift": "let view = WKWebView()",
            "app/iOS/Reader/Sources/C.swift": "import CartoTransport",
            "app/iOS/Packages/FieldKit/Sources/D.swift": "import CFNetwork",
            "app/Packages/PublishedMapKit/Sources/E.swift": "let c: NSURLConnection",
            "app/iOS/Authoring/Sources/F.swift": "let session = URLSession.shared",
            "app/Packages/CartoResources/Sources/G.swift": "import Network",
            "app/iOS/Packages/CartoTransport/Sources/H.swift": "import HuggingFace",
            "app/iOS/project.yml": "dependencies: [WebKit.framework]",
        }
        for path, source in planted.items():
            self.write(path, source + "\n")
        result = self.run_guard()
        self.assertNotEqual(result.returncode, 0)
        for path in planted:
            self.assertIn(path, result.stderr)

    def test_ios_unlisted_sources_fail(self):
        self.write("app/iOS/Other/Client.swift", "import Foundation\n")
        self.write("app/iOS/Packages/Other/Client.swift", "import Foundation\n")
        self.write("app/iOS/Loose.swift", "import Foundation\n")
        result = self.run_guard()
        self.assertNotEqual(result.returncode, 0)
        for path in ("app/iOS/Other", "app/iOS/Packages/Other", "app/iOS/Loose.swift"):
            self.assertIn(path, result.stderr)

    def test_ios_transport_and_generated_build_products_pass(self):
        self.write("app/iOS/Packages/CartoTransport/Sources/Client.swift", "let s = URLSession.shared\n")
        self.write("app/iOS/build/DerivedData/Generated.swift", "import WebKit\n")
        self.write("app/iOS/BetterCartographyMobile.xcodeproj/project.pbxproj", "")
        result = self.run_guard()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_headless_configuration_and_executable_are_local_only(self):
        for path, source in (
            (SOURCES / "Headless/Client.swift", "let session = URLSession.shared\n"),
            (SOURCES / "Headless/Client.swift", "let installer = ModelInstaller.self\n"),
            (Path("app/Headless/main.swift"), "import HuggingFace\n"),
        ):
            with self.subTest(path=path, source=source):
                self.write(path, source)
                self.assert_fails(str(path))
                (self.root / path).unlink()

    def test_the_repository_passes(self):
        result = subprocess.run([str(SCRIPT)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
