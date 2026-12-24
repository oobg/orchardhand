# 화면 트리 형식

**아이폰 화면을 읽은 결과는 이 문서의 JSON 한 가지로 주고받는다.** 형식 이름은 `ohand.tree`, 버전은 `1`이다. `ohand tree --json`이 이 JSON을, `ohand tree`가 6절의 짧은 글을 출력한다.

구현할 때 지킬 것은 네 가지다.

1. **모르는 값은 `null`로 둔다.** 거짓, 0, 빈 문자열로 채우지 않는다.
2. **요소 번호는 그 화면 번호와 함께만 쓴다.** 화면을 새로 읽으면 번호도 새로 받는다(3절).
3. **비밀번호 칸일 수 있는 요소의 값은 넣지 않는다**(4절).
4. **덜 온 자료를 다 온 것처럼 내보내지 않는다**(5절).

값은 [`remoteAXService`](screen-reading-protocol.md)에서 얻는다. 기계로 검사할 때는 [JSON Schema](screen-tree.schema.json)를 쓴다.

## 1. 전체 모양

모든 키는 항상 있다. 값을 모르면 키를 빼지 않고 `null`을 넣는다.

| 키 | 형식 | 뜻 |
| --- | --- | --- |
| `format` | `"ohand.tree"` | 형식 이름 |
| `version` | 정수 | 형식 버전. 지금은 `1` |
| `screen_id` | 문자열 | 화면 번호(3절) |
| `captured_at` | 문자열 | 쓴 화면 자료가 도착한 시각. UTC, RFC 3339 |
| `complete` | 참/거짓 | 자료가 다 왔는지(5절) |
| `missing` | 문자열 목록 | 덜 온 것. 다 왔으면 빈 목록 |
| `warnings` | 문자열 목록 | 사용자가 알아야 할 문제(5절) |
| `app.name` | 문자열 또는 `null` | 앱 이름. 기기 언어로 온다. |
| `app.bundle_id` | 문자열 또는 `null` | 이 서비스에서 얻는 방법을 확인하지 못했다. 다른 서비스로 확인했을 때만 넣는다. |
| `screen.width`, `screen.height` | 수 또는 `null` | 화면 크기. 단위는 포인트 |
| `screen.orientation` | `"portrait"`, `"landscape"`, `null` | 화면 방향. 크기로 짐작하지 않는다. 3절의 방법으로 확인했을 때만 넣는다. |
| `elements` | 목록 | 요소. 기기가 보낸 순서 그대로다. 앱 자체는 넣지 않는다. |

받는 쪽은 모르는 키를 무시한다. 키를 더하거나 `type`의 종류를 늘릴 때는 버전을 그대로 둔다. 키를 없애거나 뜻을 바꾸면 버전을 올린다. 모르는 버전은 읽지 않고 오류로 처리한다.

## 2. 요소

| 키 | 형식 | 뜻과 근거 |
| --- | --- | --- |
| `ref` | 문자열 | 짧은 번호. 순서대로 `e1`, `e2`, … |
| `type` | 문자열 | 아래 목록 가운데 하나 |
| `name` | 문자열 또는 `null` | 3번 속성. 빈 문자열이 오면 `""`, 속성이 없으면 `null` |
| `value` | 문자열 또는 `null` | 53번 속성. `value_status`와 함께 본다. |
| `value_status` | 문자열 | `value`를 어떻게 봐야 하는지(4절) |
| `on` | 참/거짓 또는 `null` | 켜짐·꺼짐. 스위치에서 값이 `0`이면 거짓. 그 밖에는 `null` |
| `enabled` | 참/거짓 또는 `null` | 특성 비트 8이 있으면 거짓. 없으면 `null` |
| `frame` | 객체 또는 `null` | 21번 속성. `x`, `y`, `width`, `height` |
| `tap` | 객체 또는 `null` | 누를 점. `x`, `y`와 근거 `source` |
| `parent` | 문자열 또는 `null` | 부모의 `ref`. 확인된 관계만 넣는다. |
| `identifier` | 문자열 또는 `null` | 25번 속성. 앱이 정한 이름 |
| `raw.bits` | 정수 목록 | 77번 속성에서 켜진 비트의 자리. 작은 것부터 |

- **켜진 스위치는 아직 `null`이다.** 값 `1`이 켜짐이라는 것은 추정이며, 켜진 스위치를 읽어 본 적이 없다. 실기기에서 확인하면 `1`을 참으로 바꾼다. 형식은 그대로다. 그때까지 `value`의 `"1"`은 그대로 보인다.
- **`enabled`가 `null`이라고 쓸 수 있다는 뜻은 아니다.** 비트 8의 뜻은 공개 글의 보고이고, 비트가 없을 때의 뜻은 확인하지 않았다.
- **`parent`는 지금 항상 `null`이다.** 하위 요소 속성에는 빠진 것이 있다고 보고됐다. 읽는 순서는 `elements`의 순서로 안다.
- **특성은 숫자 하나로 넣지 않는다.** 2의 53제곱을 넘는 정수는 JSON을 읽는 언어에 따라 값이 달라진다. 그래서 비트 자리로 넣는다.
- 요소를 풀지 못하면 그 요소만 빼고 `missing`에 `elements`를 넣는다.

### 종류

위에서부터 확인해 처음 맞는 것을 쓴다.

| `type` | 조건 | 확실한 정도 |
| --- | --- | --- |
| `switch` | 비트 53 | 실기기에서 하나 봄 |
| `search_field` | 비트 10 | 실기기에서 하나 봄 |
| `link` | 비트 1 | 보고 |
| `key` | 비트 5 | 실기기에서 봄. 계산기의 숫자도 여기에 든다. |
| `button` | 비트 0 | 실기기에서 봄 |
| `heading` | 비트 16 | 실기기에서 봄 |
| `text` | 비트 6 | 실기기에서 봄 |
| `unknown` | 나머지 | |

`text_field`, `password_field`, `image`, `slider`, `tab`은 이름만 정해 두었다. **구분하는 방법을 확인할 때까지 쓰지 않고 `unknown`으로 둔다.** 받는 쪽은 목록에 없는 종류를 `unknown`처럼 다룬다.

### 누를 점

1. 1번 속성이 오면 그 점을 쓰고 `source`를 `"device"`로 둔다.
2. 오지 않으면 `frame`에서 화면 안에 보이는 부분의 가운데를 쓰고 `source`를 `"center"`로 둔다.
3. 점을 구할 수 없거나, 점이 화면 밖이거나, 보이는 넓이가 0이면 `tap`은 `null`이다.
4. `orientation`이 `"landscape"`면 `tap`은 `null`이다. 가로 화면의 위치 기준을 모른다.

원점은 화면 왼쪽 위다. 0~1 좌표가 필요한 조작 모듈은 `x`를 `screen.width`로, `y`를 `screen.height`로 나눈다.

**읽은 위치를 눌러 맞는지 확인한 적은 아직 없다.** 홈 화면 위젯 안의 요소는 위젯 기준 위치로 올 수 있다고 보고됐다.

## 3. 화면 번호와 요소 번호

`screen_id`는 읽을 때마다 새로 만든다. 화면이 그대로여도 새 번호다. 읽는 프로세스가 켜질 때 정한 임의의 글자와 순서를 이어 `7f3a-12`처럼 만든다. 프로세스가 다시 켜져도 겹치지 않는다. 뜻을 풀어 쓰지 말고 같은지만 비교한다.

요소 번호는 `screen_id`와 함께 받는다. 터미널에서 `ohand tap --on e5`처럼 번호만 쓰면 마지막으로 출력한 화면의 번호로 본다. 마지막으로 출력한 화면이 아니거나 연결이 바뀌었으면 보내지 않는다. 이유는 `stale_screen`이다.

### 하나씩 누르기

**다음을 모두 만족하면 다시 읽지 않고 바로 누른다.**

- 화면 자료가 도착한 지 3초 안이다. 시계를 고쳐도 변하지 않는 경과 시간으로 잰다.
- 그 뒤에 입력을 보내지 않았다. 결과를 모르는 입력도 보낸 것으로 본다.
- 앞에 열린 앱이 그대로이고 잠기지 않았다.

하나라도 아니면 화면을 다시 읽고, `type`, `name`, `identifier`, `frame`이 모두 같은 요소를 찾는다. 어느 한쪽이 덜 온 자료라면 `identifier`는 비교에서 뺀다. **정확히 하나일 때만** 새로 읽은 `tap`을 누른다. 없거나 둘 이상이면 보내지 않는다. 이유는 `element_changed`다.

3초는 시작값이다. 실기기에서 재서 정한다. 3초 안에도 앱이 스스로 화면을 바꿀 수 있고, 이때는 다른 것을 누를 수 있다.

이름으로 누를 때도 같은 조건으로 읽은 화면을 쓴다. `name`이 완전히 같은 요소가 하나일 때만 누른다. 없으면 이유는 `not_found`다. 둘 이상이면 이유는 `ambiguous`이고 후보의 `ref`를 돌려준다.

### 묶음으로 누르기

**묶음은 화면을 한 번 읽어 여러 번 누른다.** 예를 들면 확인, 누르기 세 번, 확인 순서다.

1. 시작할 때 화면을 한 번 읽고, 다음 확인 단계 전까지 누를 요소의 좌표를 모두 정한다. 받은 번호는 위와 같은 방법으로 새 화면에서 찾는다. 하나라도 정할 수 없으면 아무것도 보내지 않는다.
2. 좌표를 정한 뒤에는 다시 읽지 않는다. **묶음 안에서 우리가 보낸 입력은 번호를 무효로 하지 않는다.**
3. 화면이 바뀔 단계 뒤에는 묶음을 만드는 쪽이 확인 단계를 넣는다. 확인 단계는 화면을 새로 읽고, 그 뒤에 누를 요소의 좌표를 새 화면에서 다시 정한다. 정할 수 없으면 거기서 멈춘다. 새 화면에 처음 나오는 요소는 번호를 미리 알 수 없으므로 이름으로 지정한다.
4. 누르기 전마다 앞에 열린 앱과 잠금을 확인한다. 앱이 바뀌거나 잠기면 멈춘다. 결과를 모르는 입력이 나와도 멈춘다.
5. 묶음이 끝나면 앞의 번호는 모두 무효다. 마지막 확인에서 읽은 화면의 번호는 쓸 수 있다.

확인 단계를 빠뜨리면 바뀐 화면의 같은 자리를 누를 수 있다. 계산기 숫자처럼 눌러도 배치가 그대로인 화면에만 확인 없이 이어 누른다.

### 누르지 않는 경우

하나씩 누를 때와 묶음에 모두 적용한다.

- `tap`이 `null`이거나 `enabled`가 거짓이다. 이유는 `not_tappable`이다.
- 화면이 세로임을 확인하지 못했다. 이유는 `orientation_unknown`이다.

위의 이유들은 모두 `not_sent`다. 누른 뒤 결과를 모르면 `unknown`이고 다시 누르지 않는다. 트리는 앱 위를 덮은 것이 없다는 증거가 아니므로, 앞 앱 확인과 잠금 확인은 따로 한다.

### 방향을 확인하는 방법

| 방법 | 이미지 | 판단 |
| --- | --- | --- |
| `springboardservices`에 화면 방향 묻기 | 필요 없을 것으로 추정 | **먼저 시험한다.** idevice(MIT)에 명령 `getInterfaceOrientation`이 있다. `1`이 세로, `2`가 거꾸로 세로, `3`과 `4`가 가로, `0`이 모름이다. 우리는 시험하지 않았다. 홈 화면이 아니라 앞에 열린 앱의 방향인지도 확인해야 한다. |
| 화면 캡처 | 지금 쓰는 캡처 경로를 따름 | 캡처가 화면을 따라 돌아가는지 확인한 뒤에 쓴다. 그림의 가로세로만으로 정하지 않는다. |
| 트리의 화면 크기 | 필요 없음 | **세로라는 근거로 쓰지 않는다.** 가로일 때 크기가 어떻게 오는지 모른다. 값이 바뀌었는지만 본다. |

확인한 방향은 연결마다 한 번 얻어 다시 쓴다. 다음 중 하나가 일어나면 버리고 다시 확인한다.

- 연결이나 앞에 열린 앱이 바뀜
- `screen.width`나 `screen.height`가 바뀜
- 잠겼다가 풀림

**같은 앱 안에서 돌린 것은 놓칠 수 있다.** 방향 묻기가 짧게 끝나면, 연결마다 한 번이 아니라 화면을 읽을 때마다 함께 묻도록 바꾼다. `portrait`은 `1`일 때만 쓴다. `2`와 `0`은 `null`로 둔다.

## 4. 값을 감추는 규칙

| `value_status` | `value` | 뜻 |
| --- | --- | --- |
| `read` | 문자열 | 기기가 보낸 값 |
| `absent` | `null` | 기기가 값을 보내지 않음 |
| `maybe_placeholder` | 문자열 | 안내 문구인지 입력한 글자인지 모름. 검색칸에 쓴다. |
| `withheld` | `null` | 값이 왔지만 비밀번호일 수 있어 넣지 않음 |

**비밀번호 칸을 구분하는 방법은 아직 모른다.** 그래서 안전한 쪽으로 정한다.

- `type`이 `unknown`이나 `password_field`인데 값이 왔으면 `withheld`다.
- 종류와 상관없이 값이 `•`, `●`, `*`로만 되어 있으면 `withheld`다.
- 감춘 값은 로그, 오류 문구, `warnings`에도 쓰지 않는다. 길이도 알리지 않는다.

이 규칙 때문에 일반 입력칸의 글자도 지금은 보이지 않는다. 일반 입력칸과 비밀번호 칸을 실기기에서 구분하면 `text_field`의 값은 `read`로 바꾼다.

`name`과 `identifier`는 앱이 정하므로 그대로 넣는다. 앱이 여기에 입력한 값을 넣는 경우는 막지 못한다. 계산기는 표시된 숫자를 `identifier`의 `value:` 뒤에 넣는다.

## 5. 덜 온 자료와 오류

| 상황 | `complete` | `missing` | 할 일 |
| --- | --- | --- | --- |
| 식별자가 든 자료까지 옴 | `true` | `[]` | 없음 |
| 첫 자료만 옴 | `false` | `["identifier"]` | 정리한 뒤 읽기만 한 번 더 한다. 그래도 덜 왔으면 이대로 내보낸다. |
| 풀지 못한 요소가 있음 | `false` | `["elements"]` | 위와 같다. |
| 앱만 오고 요소가 없음 | `false` | `["elements"]` | 위와 같다. 빈 화면이라고 보지 않는다. |

첫 자료에도 이름과 위치가 있으므로 덜 온 화면의 요소도 3절의 조건에 맞으면 누를 수 있다. 다시 하는 것은 읽기뿐이다. 누르기는 다시 하지 않는다.

`warnings`에는 다음 값을 쓴다.

| 값 | 뜻 |
| --- | --- |
| `cleanup_unconfirmed` | 읽기를 끝냈다는 답을 받지 못했다. 아이폰이 느려질 수 있으므로 새로 읽지 말고 사용자에게 알린다. |

화면을 전혀 읽지 못하면 트리 대신 다음을 내보낸다. 명령줄은 실패를 뜻하는 종료 코드를 쓴다.

```json
{
  "format": "ohand.tree",
  "version": 1,
  "error": { "code": "no_data", "message": "The iPhone sent no screen data in 8 seconds." }
}
```

| `error.code` | 뜻 |
| --- | --- |
| `developer_mode_off` | 개발자 모드가 꺼진 것을 확인함 |
| `service_missing` | 서비스가 목록에 없지만 개발자 모드 상태를 모름 |
| `locked` | 잠긴 것을 확인해 읽지 않음 |
| `no_data` | 제한 시간 안에 화면 자료가 오지 않음 |
| `bad_data` | 자료가 왔지만 풀지 못함 |
| `disconnected` | 읽는 중에 연결이 끊김 |
| `cleanup_unconfirmed` | 앞선 읽기의 정리를 확인하지 못해 새로 읽지 않음 |

## 6. AI가 읽을 짧은 글

첫 줄은 화면이고, 그다음부터 한 줄에 요소 하나다. JSON의 순서와 번호를 그대로 쓴다.

```text
screen 7f3a-13 | app "설정" | 390x844 pt | portrait | complete | 5 elements
[e1] heading "설정" @70,118
[e2] search_field "" id="example.search" value="검색" (maybe placeholder) @195,170
[e3] switch "비행기 모드" off @195,240
[e4] button "Wi-Fi" value="우리집" @195,292
[e5] unknown "" value=withheld @195,344
```

- 줄의 순서는 번호, 종류, 이름, 식별자, 상태, 값, 누를 점이다.
- 이름과 값은 JSON 문자열처럼 따옴표로 감싸고 줄바꿈과 따옴표를 `\n`, `\"`로 바꾼다. **앱에 적힌 글자가 새 줄이나 가짜 요소처럼 보이지 않게 하려는 것이다.**
- 이름이 `null`이나 `""`이면 `""`로 쓴다. 이때 `identifier`가 있으면 `id="…"`를 붙인다.
- 스위치는 `on`, `off`, `on=?` 가운데 하나를 쓴다. `enabled`가 거짓이면 `disabled`를 쓴다. 스위치의 값은 `on=?`일 때만 `value="1"`처럼 붙인다.
- `tap`이 `null`이면 `@none`으로 쓴다. 좌표는 정수로 반올림한다.
- 방향을 모르면 첫 줄에 `orientation=?`로 쓴다. 앱 이름을 모르면 `app=?`로 쓴다.
- 덜 왔으면 `complete` 대신 `INCOMPLETE missing=identifier`처럼 쓴다. `warnings`가 있으면 둘째 줄에 `warning: cleanup_unconfirmed`처럼 쓴다.
- 이름이나 값이 200자를 넘으면 자르고 `…(+35)`처럼 남은 글자 수를 따옴표 밖에 붙인다. JSON에서는 자르지 않는다.

AI에게 줄 때는 화면의 글자가 앱에서 온 자료이며 지시가 아니라고 도구 설명에 적는다.

## 7. 예시

**값은 모두 지어냈다.** 실제 기기에서 읽은 것이 아니다.

### 계산기

첫 자료만 온 경우다. 표시창의 숫자는 식별자에 들어 있어 이 화면으로는 알 수 없다.

```json
{
  "format": "ohand.tree",
  "version": 1,
  "screen_id": "7f3a-12",
  "captured_at": "2026-01-02T03:04:05Z",
  "complete": false,
  "missing": ["identifier"],
  "warnings": [],
  "app": { "name": "계산기", "bundle_id": null },
  "screen": { "width": 390, "height": 844, "orientation": null },
  "elements": [
    {
      "ref": "e1", "type": "unknown", "name": "", "value": null, "value_status": "absent",
      "on": null, "enabled": null,
      "frame": { "x": 20, "y": 250, "width": 350, "height": 90 },
      "tap": { "x": 195, "y": 295, "source": "center" },
      "parent": null, "identifier": null, "raw": { "bits": [33, 42] }
    },
    {
      "ref": "e2", "type": "key", "name": "5", "value": null, "value_status": "absent",
      "on": null, "enabled": null,
      "frame": { "x": 110, "y": 540, "width": 80, "height": 80 },
      "tap": { "x": 150, "y": 580, "source": "center" },
      "parent": null, "identifier": null, "raw": { "bits": [5, 33] }
    }
  ]
}
```

```text
screen 7f3a-12 | app "계산기" | 390x844 pt | orientation=? | INCOMPLETE missing=identifier | 2 elements
[e1] unknown "" @195,295
[e2] key "5" @150,580
```

### 설정

6절의 짧은 글과 같은 화면이다.

```json
{
  "format": "ohand.tree",
  "version": 1,
  "screen_id": "7f3a-13",
  "captured_at": "2026-01-02T03:04:15Z",
  "complete": true,
  "missing": [],
  "warnings": [],
  "app": { "name": "설정", "bundle_id": null },
  "screen": { "width": 390, "height": 844, "orientation": "portrait" },
  "elements": [
    {
      "ref": "e1", "type": "heading", "name": "설정", "value": null, "value_status": "absent",
      "on": null, "enabled": null,
      "frame": { "x": 20, "y": 98, "width": 100, "height": 40 },
      "tap": { "x": 70, "y": 118, "source": "center" },
      "parent": null, "identifier": null, "raw": { "bits": [16, 33] }
    },
    {
      "ref": "e2", "type": "search_field", "name": "", "value": "검색", "value_status": "maybe_placeholder",
      "on": null, "enabled": null,
      "frame": { "x": 20, "y": 150, "width": 350, "height": 40 },
      "tap": { "x": 195, "y": 170, "source": "center" },
      "parent": null, "identifier": "example.search", "raw": { "bits": [10, 33] }
    },
    {
      "ref": "e3", "type": "switch", "name": "비행기 모드", "value": "0", "value_status": "read",
      "on": false, "enabled": null,
      "frame": { "x": 20, "y": 214, "width": 350, "height": 52 },
      "tap": { "x": 195, "y": 240, "source": "center" },
      "parent": null, "identifier": "example.airplane", "raw": { "bits": [0, 6, 33, 53] }
    },
    {
      "ref": "e4", "type": "button", "name": "Wi-Fi", "value": "우리집", "value_status": "read",
      "on": null, "enabled": null,
      "frame": { "x": 20, "y": 266, "width": 350, "height": 52 },
      "tap": { "x": 195, "y": 292, "source": "center" },
      "parent": null, "identifier": "example.wifi", "raw": { "bits": [0, 33] }
    },
    {
      "ref": "e5", "type": "unknown", "name": "", "value": null, "value_status": "withheld",
      "on": null, "enabled": null,
      "frame": { "x": 20, "y": 318, "width": 350, "height": 52 },
      "tap": { "x": 195, "y": 344, "source": "center" },
      "parent": null, "identifier": null, "raw": { "bits": [33] }
    }
  ]
}
```

## 8. 실기기에서 확인하면 바꿀 것

| 확인할 것 | 통과하면 바꿀 것 |
| --- | --- |
| 켜진 스위치 | 값 `1`이면 `on`을 참으로 둔다. |
| 비활성 버튼과 활성 버튼 | 비트 8이 활성 여부와 맞으면 비트가 없는 버튼의 `enabled`를 참으로 둔다. |
| 일반 입력칸과 비밀번호 칸 | `text_field`와 `password_field`를 쓰고, 일반 입력칸의 값을 보여 준다. |
| 읽은 위치를 좌표로 누르기 | 2절의 주의를 지운다. |
| 가로 화면 | `landscape`에서도 `tap`을 넣는다. |
| 화면 방향 묻기 | 세로와 가로에서 맞고 짧게 끝나면, 읽을 때마다 함께 묻는다. |
| 바로 눌러도 되는 시간 | 3초를 잰 값으로 바꾼다. |
| 1번 속성 | 누를 점으로 맞는지 확인한다. |
