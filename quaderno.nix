{ python3Packages, fetchFromGitHub }:
with python3Packages;
buildPythonPackage {
  pname = "dpt-rp1-py";
  version = "0.1.19-unstable-2026-07-13";
  format = "setuptools";
  src = fetchFromGitHub {
    owner = "janten";
    repo = "dpt-rp1-py";
    rev = "9dda9d9a16c20477bd19374866e2095705765f96";
    sha256 = "0fyl27kli11yyk3jlbwik06gknrdqs5pd5nxmj2nz8l46gs48gka";
  };
  propagatedBuildInputs = [ httpsig requests pbkdf2 urllib3 pyyaml anytree fusepy zeroconf tqdm setuptools ];
  pythonImportsCheck = [ "dptrp1.dptrp1" ];
  doCheck = false;
}
