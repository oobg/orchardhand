# 명세 출처

[기기 제어 기능 명세](device-control.md)를 쓰면서 읽은 것과 읽지 않은 것의 기록입니다.

- 원본: [HyunSeob/iphone-cli](https://github.com/HyunSeob/iphone-cli) (MIT)
- 기준 커밋: `8f644e27e146fd26bf14fa998445b08afdb6877d`
- 읽은 날짜: 2026-12-24
- 받은 방법: 레포를 클론하지 않고 GitHub API로 아래 파일만 하나씩 받았습니다.

## 읽은 문서

| 문서 | 읽은 범위 |
|---|---|
| [README.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/README.md) | 전체 |
| [README.ko.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/README.ko.md) | 소제목, 지원 범위, 녹화, 속도, 한계. 나머지 본문은 읽지 않음 |
| [docs/onboarding.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/docs/onboarding.md) | 전체 |
| [docs/tested-devices.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/docs/tested-devices.md) | 전체 |
| [skills/iph/SKILL.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/skills/iph/SKILL.md) | 전체 |

## 읽은 이슈

이슈는 커밋에 묶이지 않으므로 읽은 날짜의 내용이 기준입니다. 소제목을 먼저 보고 증상이 있는 구간만 골랐습니다. 코드를 언급한 줄은 단어로 걸러 뺐지만 일부는 남아 있었습니다. 댓글은 읽지 않았습니다.

| 이슈 | 읽은 범위 | 건너뛴 범위 |
|---|---|---|
| [#2](https://github.com/HyunSeob/iphone-cli/issues/2) | 환경, 증상, 효과 없던 시도 | 우회 방법, 질문 |
| [#3](https://github.com/HyunSeob/iphone-cli/issues/3) | 환경, 증상, 직접 접속 결과, 재현 | 질문, 진단 파일 |
| [#5](https://github.com/HyunSeob/iphone-cli/issues/5) | 요약, 환경, 재현, 결과 | 코드 설명, 제안 |
| [#17](https://github.com/HyunSeob/iphone-cli/issues/17) | 환경, 1번과 3번 증상. 2번과 4번은 제목만 | 2번과 4번 본문, 수정 내용, 참고 |
| [#27](https://github.com/HyunSeob/iphone-cli/issues/27) | 환경, 측정, 1~3번, 6~7번 | 4~5번 본문, 코드에서 본 것, 참고 |
| [#31](https://github.com/HyunSeob/iphone-cli/issues/31) | 환경, 증상, 추가 관찰, 재현 | 첨부 |

## 읽지 않은 것

- 소스, 테스트, 스크립트, 커밋 내용, PR 설명과 diff
- `docs/how-it-works.md`. 허용된 문서에 링크가 있었지만 열지 않았습니다.
- `AGENTS.md`, `CLAUDE.md`
- 이슈 댓글과 첨부 파일, 웹사이트, 배포된 실행 파일
- 원본 도구를 설치하거나 실행하지 않았고, 아이폰에 명령을 보내지 않았습니다.

## 구현 정보 노출

허용된 문서와 이슈 본문에도 내부 구조와 구현 이름이 일부 섞여 있어 명세 작성자가 보았습니다. 이 내용은 명세에 넣지 않았고, 무엇을 보았는지는 구현 작업자가 읽지 않도록 여기에 풀어 쓰지 않고 작업 조율자에게 따로 보고합니다. 명세 작성자는 구현을 맡지 않습니다.
