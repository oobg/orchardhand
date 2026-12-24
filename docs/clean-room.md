# 직접 구현 규칙과 출처

## 규칙

- 비슷한 도구의 소스, 테스트, 커밋, 변경 내용을 읽지 않고 구현한다. 복사하거나 번역하지 않고, 의존성으로도 넣지 않는다.
- 참고할 수 있는 것은 공개 사용 문서로 확인한 기능과 동작, Apple 공식 문서, 표준 규격, 우리 아이폰에서 직접 본 [관찰 기록](observations.md)이다.
- 이미 소스를 본 사람은 무엇을 봤는지 밝히고, 관련 부분은 보지 않은 사람이 명세만 받아 구현한다.
- 라이선스를 지키며 쓰는 라이브러리는 대상이 아니다. idevice(MIT)와 WebDriverAgent(BSD-3)가 그렇다.

## 소스를 본 기록

2026-12-24에 첫 작업자가 아래 파일의 일부를 읽었다.

| 파일 | 영향 |
| --- | --- |
| mh-mobile/RoamRun `Rust/RoamRunDevice/src/lib.rs` | 연결을 유지하는 명령을 만들기 전에 읽었다. 커밋하지 않았다 |
| quern-dev/quern `server/device/ios/coredevice_input.py` | 입력 전 대기 시간, 화면 영상을 열지 않는 결정, 보조 키를 누르는 순서에 영향을 줬다. 커밋하지 않았다 |
| cameroncooke/AXe `DeviceServiceDirectory.swift`, sfumato-ai/agent-phone `src/ios-hid.ts` | 캡처 형식 값만 봤다. 바뀐 코드는 없다 |
| danielpaulus/go-ios, nab138/isideload 일부 | 문서의 근거로만 썼다 |

영향을 받은 누르기, 잠금, 글자 입력, 한글 변환, 연결 유지 명령은 **저장소에 넣지 않았다.** 이 소스를 보지 않은 작업자가 관찰 기록만 받아 다시 만든다. `e55de77`까지의 코드는 RoamRun, quern, AXe, agent-phone의 소스를 열기 전에 작성했다.

DroidPod는 README와 `docs/tools.md`, `docs/security.md`만 읽었다.

## 다른 도구가 적은 내용

우리가 확인한 것이 아니다. 관찰 기록과 섞지 않는다.

- RoamRun의 변경 설명: Wi-Fi에서 연 연결이 5G에서 1시간 20분 유지됐고, 셀룰러에서 끊기면 Wi-Fi로 돌아와야 다시 열 수 있다.
- quern의 주석: 가상 키보드로 붙여 넣으면 허용 창이 뜨지 않는다. **우리 아이폰에서는 떴다.**
