# Forge 测试文件管理

在 sui 工作区中，用 `python .\next-native-isolated\qa\run_tests.py forge` 运行隔离的 Cargo 测试。原有 `python .\next-forge\qa\replay_stress.py` 等脚本也会自动清除经核验的重复程序，数据库、原始记录和报告保留。

新测试使用 [forge_test.Test](forge_test.py)，需要专用启动方式时使用 [test_files](test_files.py) 的 prepare、stage 和 launch。保留相邻的 next-native-isolated/qa 目录以复用同一份清理逻辑。外部传入的已有目录不会自动接管。脚本结束时遇到仍在工作的引擎会短暂后台重试，硬中断后由下次受管测试补清。

[清理范围、恢复方式和本机验收](../../next-native-isolated/测试清理与验证.md)
