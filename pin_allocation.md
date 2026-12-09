### Pololu 

| Pin | no SD logging (standard)| bumper + line + led + no buttons | bumper + no line sensor 3 + led + button c | no bumper + line + led + button c | bumper + line + no led + button a | 
|---|---|---|---|---|---|
| GP0 | Display D/C + Button C (shared)|SD Card SPI0 RX | **Button C** | **Button C** | SD Card SPI0 RX | 
| GP1 | Display Reset|SD Card SPI0 CSn | SD Card SPI0 CSn | SD Card SPI0 CSn | SD Card SPI0 CSn |
| GP2 | Display clock|SD Card SPI0 SCK | SD Card SPI0 SCK | SD Card SPI0 SCK | SD Card SPI0 SCK |
| GP3 | Display data + RGB LED data (shared)|SD Card SPI0 TX | SD Card SPI0 TX | SD Card SPI0 TX | SD Card SPI0 TX |
| GP4 | IMU SDA|IMU SDA | IMU SDA | IMU SDA | IMU SDA |
| GP5 | IMU SCL|IMU SCL | IMU SCL | IMU SCL | IMU SCL |
| GP6 | RGB LED clock|- | - | - | - |
| GP7 | Buzzer PWM|Buzzer PWM | Buzzer PWM | Buzzer PWM | Buzzer PWM |
| GP8 |  Right encoder A| Right encoder A | Right encoder A | Right encoder A | Right encoder A |
| GP9 |  Right encoder B| Right encoder B | Right encoder B | Right encoder B | Right encoder B |
| GP10 | Right motor dir| Right motor dir | Right motor dir | Right motor dir | Right motor dir |
| GP11 | Left motor dir| Left motor dir | Left motor dir | Left motor dir | Left motor dir |
| GP12 | Left encoder A| Left encoder A | Left encoder A | Left encoder A | Left encoder A |
| GP13 | Left encoder B| Left encoder B | Left encoder B | Left encoder B | Left encoder B |
| GP14 | Right motor pwm| Right motor pwm | Right motor pwm | Right motor pwm | Right motor pwm |
| GP15 | Left motor pwm| Left motor pwm | Left motor pwm | Left motor pwm | Left motor pwm |
| GP16 | Bumper right | Bumper right | Bumper right | **SD Card SPI0 RX** | Bumper right |
| GP17 | Bumper left | Bumper left | Bumper left | Bumper left | Bumper left |
| GP18 | Line sensor 5| Line sensor 5 | Line sensor 5 | Line sensor 5 | Line sensor 5 |
| GP19 | Line sensor 4| Line sensor 4 | Line sensor 4 | Line sensor 4 | Line sensor 4 |
| GP20 | Line sensor 3| Line sensor 3 | **SD Card SPI0 RX** | Line sensor 3 | Line sensor 3 |
| GP21 | Line sensor 2| Line sensor 2 | Line sensor 2 | Line sensor 2 | Line sensor 2 |
| GP22 | Line sensor 1| Line sensor 1 | Line sensor 1 | Line sensor 1 | Line sensor 1 |
| GP23 | Bump emitter | Bump emitter | Bump emitter | Bump emitter | Bump emitter |
| GP24 | -|- | - | - | - |
| GP25 | Yellow LED + Button A (shared)|Yellow LED | Yellow LED | Yellow LED | **Button A** |
| GP26 | Line sensor emitter + Battery ADC |Line sensor emitter | Line sensor emitter | Line sensor emitter | Line sensor emitter |
| GP27 | -|- | - | - | - |
| GP28 | UART0 TX|UART0 TX | UART0 TX | UART0 TX | UART0 TX |
| GP29 | UART0 RX|UART0 RX | UART0 RX | UART0 RX | UART0 RX |
| QSPI_SS | Flash CS + Button B (BOOTSEL)|Flash CS + Button B | Flash CS + Button B | Flash CS + Button B | Flash CS + Button B |

Shared pins are read by briefly disabling the output driver; see [fw-rp2040/README.md](fw-rp2040/README.md#shared-pins).

### XIAO-nRF52840-Plus
| XIAO Pin | Function |
|---|---|
| D0 | SD Card SPI CS |
| D1 | ToF SPI1 CS |
| D2 | - |
| D3 | - |
| D4 | - |
| D5 | - |
| D6 | UART TX |
| D7 | UART RX |
| D8 | SD Card SPI_SCK |
| D9 | SD Card SPI_MISO |
| D10 | SD Card SPI_MOSI |
| D11 | - |
| D12 | - |
| D13 | - |
| D14 | - |
| D15 | - |
| D16 | - |
| D17 | ToF SCK1 |
| D18 | ToF MISO1 |
| D19 | ToF MOSI1 |
| ADC_BAT | - |
| Reset | - |
| RF Switch Port Select | - |
| RF Switch Power | - |
| CHARGE_LED | - |
| USER_LED_R | LED |
| USER_LED_B | LED|
| USER_LED_G | LED|

